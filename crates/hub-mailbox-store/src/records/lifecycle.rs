//! Final ciphertext verification, pointer activation and charged garbage transitions.

use super::{decode_row, pointer, policy};
use crate::transaction::WriteTransaction;
use crate::{Result, Store, StoreError, counters, schema, tables};
use hub_core::mailbox::storage_types::record_rows::StoredRecordState;
use hub_core::mailbox::{
    ids::AllocationId,
    records::{RecordHead, RecordKind, RequestPolicy},
    storage_types::{
        record_rows::{CandidateRecordRow, RecordGcRow, StoredRecordRow},
        retirement::RetiredAuthorityRecord,
    },
};

impl Store {
    pub(super) fn activate_record(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        head: &RecordHead,
        candidate: &CandidateRecordRow,
        now: u64,
    ) -> Result<()> {
        if candidate.received_bytes != u64::from(head.total_bytes) {
            return Err(StoreError::Integrity);
        }
        self.current_publisher_slot(tx, allocation, head.publisher_slot)?;
        let mut pointer = pointer(tx, allocation, head.kind)?;
        if pointer.candidate != Some(head.record_id) || pointer.current != head.expected_current {
            return Err(StoreError::Conflict);
        }
        let policy = verify_pages(tx, allocation, head)?;
        if let Some(policy) = policy {
            self.install_request_policy_tx(tx, allocation, &policy, now)?;
        }
        let key = schema::record_key(allocation, head.kind, &head.record_id);
        tables::put(
            tx,
            schema::RECORD_HEADS,
            &key,
            &StoredRecordRow {
                head: candidate.head.clone(),
                state: StoredRecordState::CURRENT,
                charged_bytes: candidate.reserved_charge,
                ext: Default::default(),
            },
        )?;
        tables::remove(tx, schema::RECORD_CANDIDATES, &key)?;
        let previous = pointer.current;
        pointer.current = Some(head.record_id);
        pointer.candidate = None;
        pointer.steady_bytes = pointer
            .steady_bytes
            .checked_add(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        let mut usage = super::usage(tx, allocation)?;
        let mut global = counters::global(tx)?;
        usage.record_candidates = usage
            .record_candidates
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?;
        usage.record_steady_bytes = usage
            .record_steady_bytes
            .checked_add(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        global.record_steady_bytes = global
            .record_steady_bytes
            .checked_add(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        if previous.is_some() && head.kind == RecordKind::ACCOUNT_AUTHORITY {
            pointer.supersession_sequence = pointer
                .supersession_sequence
                .checked_add(1)
                .ok_or(StoreError::Integrity)?;
        }
        counters::put_global(tx, &global)?;
        counters::put_allocation_usage(tx, allocation, &usage)?;
        tables::put(
            tx,
            schema::RECORD_POINTERS,
            &schema::record_prefix(allocation, head.kind),
            &pointer,
        )?;
        if let Some(old) = previous {
            if head.kind == RecordKind::ACCOUNT_AUTHORITY {
                let old_key = schema::record_key(allocation, head.kind, &old);
                let mut stored: StoredRecordRow = tables::get(tx, schema::RECORD_HEADS, &old_key)?
                    .ok_or(StoreError::Integrity)?;
                if stored.state != StoredRecordState::CURRENT {
                    return Err(StoreError::Integrity);
                }
                stored.state = StoredRecordState::RETIRED;
                let mut retired = RetiredAuthorityRecord::at_supersession(
                    old,
                    pointer.supersession_sequence,
                    stored.charged_bytes,
                    now,
                    crate::policy::MAX_RETENTION_DAYS,
                    0,
                )
                .map_err(|_| StoreError::Integrity)?;
                retired.retire_after_day =
                    retired.retire_after_day.max(candidate.retire_previous_day);
                tables::put(tx, schema::RECORD_HEADS, &old_key, &stored)?;
                tables::put(tx, schema::RECORD_RETIRED, &old_key, &retired)?;
            } else {
                self.retire_to_gc(tx, allocation, head.kind, old)?;
            }
        }
        Ok(())
    }

    pub(super) fn abandon_candidate(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        kind: RecordKind,
        id: [u8; 32],
    ) -> Result<()> {
        let key = schema::record_key(allocation, kind, &id);
        let candidate: CandidateRecordRow =
            tables::get(tx, schema::RECORD_CANDIDATES, &key)?.ok_or(StoreError::Integrity)?;
        let head = candidate.head.decode()?;
        let mut pointer = pointer(tx, allocation, kind)?;
        if pointer.candidate != Some(id) || pointer.current == Some(id) {
            return Err(StoreError::Integrity);
        }
        if tables::raw_get(tx, schema::RECORD_GC, &key)?.is_some() {
            return Err(StoreError::Integrity);
        }
        // The candidate owns only the pages that arrived (MS-1), so release
        // exactly those bytes now instead of a declared-page GC row.
        let mut pages = 0_u32;
        let mut page_bytes = 0_u64;
        for index in 0..head.page_count {
            let page_key = schema::page_key(allocation, kind, &id, index);
            if let Some(page) = tables::remove(tx, schema::RECORD_PAGES, &page_key)? {
                pages = pages.checked_add(1).ok_or(StoreError::Integrity)?;
                page_bytes = page_bytes
                    .checked_add(u64::try_from(page.len()).map_err(|_| StoreError::Integrity)?)
                    .ok_or(StoreError::Integrity)?;
            }
        }
        let reserved = policy::HEAD_CHARGE
            .checked_add(
                u64::from(pages)
                    .checked_mul(policy::PAGE_CHARGE)
                    .ok_or(StoreError::Integrity)?,
            )
            .and_then(|charge| charge.checked_add(page_bytes))
            .ok_or(StoreError::Integrity)?;
        if pages != candidate.received_pages
            || page_bytes != candidate.received_bytes
            || reserved != candidate.reserved_charge
        {
            return Err(StoreError::Integrity);
        }
        pointer.candidate = None;
        pointer.charged_bytes = pointer
            .charged_bytes
            .checked_sub(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        let mut global = counters::global(tx)?;
        let mut usage = super::usage(tx, allocation)?;
        global.record_bytes = global
            .record_bytes
            .checked_sub(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        let charged = usage
            .record_bytes
            .checked_sub(candidate.reserved_charge)
            .ok_or(StoreError::Integrity)?;
        counters::set_record_bytes(&mut global, &mut usage, charged)?;
        usage.record_candidates = usage
            .record_candidates
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?;
        if kind == RecordKind::ACCOUNT_AUTHORITY {
            usage.authority_snapshots = usage
                .authority_snapshots
                .checked_sub(1)
                .ok_or(StoreError::Integrity)?;
        }
        tables::remove(tx, schema::RECORD_CANDIDATES, &key)?;
        counters::put_global(tx, &global)?;
        counters::put_allocation_usage(tx, allocation, &usage)?;
        tables::put(
            tx,
            schema::RECORD_POINTERS,
            &schema::record_prefix(allocation, kind),
            &pointer,
        )
    }

    pub(super) fn retire_to_gc(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        kind: RecordKind,
        id: [u8; 32],
    ) -> Result<()> {
        let key = schema::record_key(allocation, kind, &id);
        let mut stored: StoredRecordRow =
            tables::get(tx, schema::RECORD_HEADS, &key)?.ok_or(StoreError::Integrity)?;
        if stored.state == StoredRecordState::DELETING {
            return Ok(());
        }
        let mut pointer = pointer(tx, allocation, kind)?;
        if pointer.current == Some(id) || pointer.candidate == Some(id) {
            return Err(StoreError::Integrity);
        }
        if kind == RecordKind::ACCOUNT_AUTHORITY {
            let retired: RetiredAuthorityRecord =
                tables::get(tx, schema::RECORD_RETIRED, &key)?.ok_or(StoreError::Integrity)?;
            if stored.state != StoredRecordState::RETIRED
                || retired.record_id != id
                || retired.charged_bytes != stored.charged_bytes
            {
                return Err(StoreError::Integrity);
            }
        }
        let mut global = counters::global(tx)?;
        let mut usage = super::usage(tx, allocation)?;
        pointer.steady_bytes = pointer
            .steady_bytes
            .checked_sub(stored.charged_bytes)
            .ok_or(StoreError::Integrity)?;
        global.record_steady_bytes = global
            .record_steady_bytes
            .checked_sub(stored.charged_bytes)
            .ok_or(StoreError::Integrity)?;
        usage.record_steady_bytes = usage
            .record_steady_bytes
            .checked_sub(stored.charged_bytes)
            .ok_or(StoreError::Integrity)?;
        if kind == RecordKind::ACCOUNT_AUTHORITY {
            usage.authority_snapshots = usage
                .authority_snapshots
                .checked_sub(1)
                .ok_or(StoreError::Integrity)?;
        }
        stored.state = StoredRecordState::DELETING;
        tables::put(tx, schema::RECORD_HEADS, &key, &stored)?;
        tables::put(
            tx,
            schema::RECORD_GC,
            &key,
            &RecordGcRow {
                remaining_charge: stored.charged_bytes,
                next_page: 0,
                ext: Default::default(),
            },
        )?;
        tables::remove(tx, schema::RECORD_RETIRED, &key)?;
        counters::put_global(tx, &global)?;
        counters::put_allocation_usage(tx, allocation, &usage)?;
        tables::put(
            tx,
            schema::RECORD_POINTERS,
            &schema::record_prefix(allocation, kind),
            &pointer,
        )
    }
}

fn verify_pages(
    tx: &WriteTransaction,
    allocation: AllocationId,
    head: &RecordHead,
) -> Result<Option<RequestPolicy>> {
    let mut digest = blake3::Hasher::new();
    let mut total = 0_u64;
    let mut request_policy = None;
    for index in 0..head.page_count {
        let page = tables::raw_get(
            tx,
            schema::RECORD_PAGES,
            &schema::page_key(allocation, head.kind, &head.record_id, index),
        )?
        .ok_or(StoreError::Integrity)?;
        policy::page_shape(head, index, &page)?;
        total = total
            .checked_add(page.len() as u64)
            .ok_or(StoreError::Integrity)?;
        let length = u32::try_from(page.len()).map_err(|_| StoreError::Integrity)?;
        digest.update(&length.to_be_bytes());
        digest.update(&page);
        if head.kind == RecordKind::REQUEST_POLICY {
            if blake3::hash(&page).as_bytes() != &head.plaintext_hash {
                return Err(StoreError::Malformed);
            }
            request_policy = Some(decode_row(&page)?);
        }
    }
    if total != u64::from(head.total_bytes) || digest.finalize().as_bytes() != &head.digest {
        return Err(StoreError::Malformed);
    }
    Ok(request_policy)
}
