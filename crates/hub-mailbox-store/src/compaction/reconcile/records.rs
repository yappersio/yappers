//! Record pointers, immutable ciphertext digests and in-progress reservations are reconciled.

use super::*;
use crate::records::policy;
use hub_core::mailbox::{
    records::{RecordHead, RecordKind},
    storage_types::{
        record_rows::{CandidateRecordRow, RecordGcRow, StoredRecordRow, StoredRecordState},
        retirement::RetiredAuthorityRecord,
    },
};
use redb::TableHandle;

pub(super) fn verify(
    tx: &impl ReadTables,
    allocation: AllocationId,
    usage: &AllocationUsage,
) -> Result<()> {
    let mut charged = 0;
    let mut steady = 0;
    let mut candidates = 0;
    let mut authority = 0;
    for kind in [
        RecordKind::RECOVERY,
        RecordKind::REQUEST_POLICY,
        RecordKind::ACCOUNT_AUTHORITY,
    ] {
        let pointer = crate::records::pointer(tx, allocation, kind)?;
        let mut kind_charge = 0;
        let mut kind_steady = 0;
        let mut current = None;
        let mut candidate_id = None;
        walk(
            tx,
            schema::RECORD_HEADS,
            &schema::record_prefix(allocation, kind),
            |key, bytes| {
                let row: StoredRecordRow = decode(bytes)?;
                let head = row.head.decode()?;
                head_binding(key, allocation, kind, &head)?;
                if row.charged_bytes != policy::charge(&head)? {
                    return Err(StoreError::Integrity);
                }
                match row.state {
                    StoredRecordState::CURRENT | StoredRecordState::RETIRED => {
                        let pages = pages(tx, key, &head, 0, true)?;
                        if pages.0 != head.page_count || pages.1 != u64::from(head.total_bytes) {
                            return Err(StoreError::Integrity);
                        }
                        if tables::raw_get(tx, schema::RECORD_GC, key)?.is_some() {
                            return Err(StoreError::Integrity);
                        }
                        if row.state == StoredRecordState::CURRENT {
                            if current.replace(head.record_id).is_some() {
                                return Err(StoreError::Integrity);
                            }
                            if tables::raw_get(tx, schema::RECORD_RETIRED, key)?.is_some() {
                                return Err(StoreError::Integrity);
                            }
                        } else {
                            let retired: RetiredAuthorityRecord =
                                get(tx, schema::RECORD_RETIRED, key)?;
                            if kind != RecordKind::ACCOUNT_AUTHORITY
                                || retired.record_id != head.record_id
                                || retired.charged_bytes != row.charged_bytes
                            {
                                return Err(StoreError::Integrity);
                            }
                        }
                        add(&mut kind_charge, row.charged_bytes)?;
                        add(&mut kind_steady, row.charged_bytes)?;
                        if kind == RecordKind::ACCOUNT_AUTHORITY {
                            add(&mut authority, 1)?;
                        }
                    }
                    StoredRecordState::DELETING => {
                        let gc: RecordGcRow = get(tx, schema::RECORD_GC, key)?;
                        if gc.next_page > head.page_count || gc.remaining_charge > row.charged_bytes
                        {
                            return Err(StoreError::Integrity);
                        }
                        let (_, bytes) = pages(tx, key, &head, gc.next_page, false)?;
                        let minimum = policy::HEAD_CHARGE
                            .checked_add(bytes)
                            .and_then(|value| {
                                value.checked_add(
                                    u64::from(head.page_count - gc.next_page) * policy::PAGE_CHARGE,
                                )
                            })
                            .ok_or(StoreError::Integrity)?;
                        if gc.remaining_charge < minimum {
                            return Err(StoreError::Integrity);
                        }
                        add(&mut kind_charge, gc.remaining_charge)?;
                    }
                    _ => return Err(StoreError::Unsupported),
                }
                Ok(())
            },
        )?;
        walk(
            tx,
            schema::RECORD_CANDIDATES,
            &schema::record_prefix(allocation, kind),
            |key, bytes| {
                let row: CandidateRecordRow = decode(bytes)?;
                let head = row.head.decode()?;
                head_binding(key, allocation, kind, &head)?;
                if candidate_id.replace(head.record_id).is_some()
                    || head.expected_current != pointer.current
                    || tables::raw_get(tx, schema::RECORD_HEADS, key)?.is_some()
                {
                    return Err(StoreError::Integrity);
                }
                let (count, bytes) = pages(tx, key, &head, 0, false)?;
                // A candidate holds its head and the pages it received (MS-1).
                let received_charge = u64::from(count)
                    .checked_mul(policy::PAGE_CHARGE)
                    .and_then(|pages| pages.checked_add(bytes))
                    .and_then(|charge| charge.checked_add(policy::HEAD_CHARGE))
                    .ok_or(StoreError::Integrity)?;
                if count != row.received_pages
                    || bytes != row.received_bytes
                    || count >= head.page_count
                    || row.reserved_charge != received_charge
                {
                    return Err(StoreError::Integrity);
                }
                add(&mut kind_charge, row.reserved_charge)?;
                add(&mut candidates, 1)?;
                if kind == RecordKind::ACCOUNT_AUTHORITY {
                    add(&mut authority, 1)?;
                }
                Ok(())
            },
        )?;
        if pointer.current != current
            || pointer.candidate != candidate_id
            || pointer.charged_bytes != kind_charge
            || pointer.steady_bytes != kind_steady
        {
            return Err(StoreError::Integrity);
        }
        add(&mut charged, kind_charge)?;
        add(&mut steady, kind_steady)?;
    }
    if charged != usage.record_bytes
        || steady != usage.record_steady_bytes
        || candidates != u64::from(usage.record_candidates)
        || authority != u64::from(usage.authority_snapshots)
    {
        return Err(StoreError::Integrity);
    }
    Ok(())
}

fn head_binding(
    key: &[u8],
    allocation: AllocationId,
    kind: RecordKind,
    head: &RecordHead,
) -> Result<()> {
    if head.kind != kind || key != schema::record_key(allocation, kind, &head.record_id) {
        return Err(StoreError::Integrity);
    }
    Ok(())
}

fn pages(
    tx: &impl ReadTables,
    key: &[u8],
    head: &RecordHead,
    first: u32,
    complete: bool,
) -> Result<(u32, u64)> {
    let mut count = 0_u32;
    let mut total = 0_u64;
    let mut digest = blake3::Hasher::new();
    walk(tx, schema::RECORD_PAGES, key, |key, bytes| {
        let index = u32::from_be_bytes(
            key.get(66..)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or(StoreError::Integrity)?,
        );
        if index < first || (complete && index != count) {
            return Err(StoreError::Integrity);
        }
        policy::page_shape(head, index, bytes).map_err(|_| StoreError::Integrity)?;
        count = count.checked_add(1).ok_or(StoreError::Integrity)?;
        add(
            &mut total,
            u64::try_from(bytes.len()).map_err(|_| StoreError::Integrity)?,
        )?;
        digest.update(
            &u32::try_from(bytes.len())
                .map_err(|_| StoreError::Integrity)?
                .to_be_bytes(),
        );
        digest.update(bytes);
        Ok(())
    })?;
    if complete && digest.finalize().as_bytes() != &head.digest {
        return Err(StoreError::Integrity);
    }
    Ok((count, total))
}

pub(super) fn verify_indexes(tx: &impl ReadTables) -> Result<()> {
    for table in [schema::RECORD_HEADS, schema::RECORD_CANDIDATES] {
        walk(tx, table, b"", |key, _| {
            crate::records::decode_key(key)?;
            Ok(())
        })?;
    }
    walk(tx, schema::RECORD_POINTERS, b"", |key, _| {
        let kind = key
            .get(32..34)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u16::from_be_bytes)
            .ok_or(StoreError::Integrity)?;
        if key.len() != 34 {
            return Err(StoreError::Integrity);
        }
        if !RecordKind::from_code(kind).is_some_and(|kind| kind.is_known()) {
            return Err(StoreError::Unsupported);
        }
        Ok(())
    })?;
    for table in [
        schema::RECORD_PAGES,
        schema::RECORD_GC,
        schema::RECORD_RETIRED,
    ] {
        walk(tx, table, b"", |key, _| {
            let base = key.get(..66).ok_or(StoreError::Integrity)?;
            crate::records::decode_key(base)?;
            let stored: Option<StoredRecordRow> = tables::get(tx, schema::RECORD_HEADS, base)?;
            if table.name() == schema::RECORD_PAGES.name() {
                if key.len() != 70
                    || (stored.is_none()
                        && tables::raw_get(tx, schema::RECORD_CANDIDATES, base)?.is_none())
                {
                    return Err(StoreError::Integrity);
                }
            } else {
                let state = stored.ok_or(StoreError::Integrity)?.state;
                let expected = if table.name() == schema::RECORD_GC.name() {
                    StoredRecordState::DELETING
                } else {
                    StoredRecordState::RETIRED
                };
                if key.len() != 66 || state != expected {
                    return Err(StoreError::Integrity);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}
