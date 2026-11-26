//! Bounded inbox reconciliation checks body ownership, sequence indexes and slot bit counts.

use super::*;
use crate::{
    data,
    quota::{self, Scope},
    slot_counts,
};
use hub_core::mailbox::{
    copy::Copy,
    grants::GrantKind,
    ids::{GrantId, SlotId},
    storage_types::{
        control_rows::StoredGrant,
        data_rows::{CopyMetaRow, PoolKind, UsageRow},
        slots::{SlotCounterRow, SlotRecord},
    },
};
use std::collections::BTreeMap;

pub(super) fn verify(
    tx: &impl ReadTables,
    allocation: AllocationId,
    usage: &AllocationUsage,
) -> Result<u64> {
    let mut slots = BTreeMap::<u8, (SlotId, u32)>::new();
    for table in [schema::SLOTS, schema::REMOVED_SLOTS] {
        walk(tx, table, allocation.as_bytes(), |key, bytes| {
            let row: SlotRecord = decode(bytes)?;
            let slot = row.roster_slot.decode()?.slot;
            if row.allocation != allocation
                || key != schema::slot_key(allocation, slot)
                || slots.insert(row.bitmap_position, (slot, 0)).is_some()
                || slots.len() > 32
            {
                return Err(StoreError::Integrity);
            }
            data::bit(row.bitmap_position)?;
            Ok(())
        })?;
    }
    let mut ordinary = quota::empty_usage();
    let mut public = quota::empty_usage();
    let mut invitations = quota::empty_usage();
    let mut grants = BTreeMap::<GrantId, UsageRow>::new();
    let mut count = 0;
    walk(tx, schema::ORDER, allocation.as_bytes(), |order, value| {
        let id = CopyId::from_bytes(value.try_into().map_err(|_| StoreError::Integrity)?);
        let row: CopyMetaRow = get(tx, schema::COPY_META, id.as_bytes())?;
        let header = row.header.decode()?;
        if row.allocation != allocation
            || header.copy_id != id
            || order != schema::order_key(allocation, row.sequence)
            || row.sequence >= usage.next_sequence
        {
            return Err(StoreError::Integrity);
        }
        let body: Copy = get(tx, schema::COPY_BODIES, id.as_bytes())?;
        if body.header.as_bytes() != row.header.as_bytes()
            || row.charged_bytes
                != u64::try_from(body.ciphertext.len())
                    .map_err(|_| StoreError::Integrity)?
                    .checked_add(quota::RESIDENT_OVERHEAD)
                    .ok_or(StoreError::Integrity)?
            || tables::raw_get(
                tx,
                schema::EXPIRY,
                &schema::expiry_key(data::fence(header.not_after)?, id, 0),
            )?
            .is_none()
        {
            return Err(StoreError::Integrity);
        }
        for position in 0..32 {
            if row.pending_bitmap & data::bit(position)? != 0 {
                let (_, pending) = slots.get_mut(&position).ok_or(StoreError::Integrity)?;
                *pending = pending.checked_add(1).ok_or(StoreError::Integrity)?;
            }
        }
        match row.pool {
            PoolKind::ORDINARY => {
                quota::add(&mut ordinary, row.charged_bytes)?;
                if !header.grant_id.is_zero() {
                    quota::add(
                        grants
                            .entry(header.grant_id)
                            .or_insert_with(quota::empty_usage),
                        row.charged_bytes,
                    )?;
                    if grants.len() > hub_core::mailbox::grants::MAX_GRANT_DECISIONS {
                        return Err(StoreError::Integrity);
                    }
                }
            }
            PoolKind::PUBLIC => quota::add(&mut public, row.charged_bytes)?,
            PoolKind::INVITATION => quota::add(&mut invitations, row.charged_bytes)?,
            _ => return Err(StoreError::Unsupported),
        }
        for scope in quota::resident_scopes(&row)? {
            let indexed =
                tables::raw_get(tx, schema::EVICTABLE, &data::evict_key(scope, &row)?)?.is_some();
            if indexed != row.holder_evidence {
                return Err(StoreError::Integrity);
            }
        }
        if row.pool != PoolKind::ORDINARY {
            let sender = row.ext.sender.ok_or(StoreError::Integrity)?;
            if tables::raw_get(tx, schema::RATES, &crate::pools::share_key(&row, &sender)?)?
                .is_none()
            {
                return Err(StoreError::Integrity);
            }
        }
        add(&mut count, 1)
    })?;
    for (position, (slot, expected)) in &slots {
        if slot_counts::count(tx, allocation, *slot, *position)? != *expected {
            return Err(StoreError::Integrity);
        }
    }
    let mut counters = 0_u64;
    walk(
        tx,
        schema::SLOT_COUNTS,
        allocation.as_bytes(),
        |key, bytes| {
            let row: SlotCounterRow = decode(bytes)?;
            let position = key.get(32).copied().ok_or(StoreError::Integrity)?;
            if key.len() != 33 || slots.get(&position).map(|(slot, _)| *slot) != Some(row.slot) {
                return Err(StoreError::Integrity);
            }
            add(&mut counters, 1)
        },
    )?;
    if counters != u64::try_from(slots.len()).map_err(|_| StoreError::Integrity)?
        || ordinary.items != usage.resident_items
        || ordinary.bytes != usage.resident_bytes
        || public.items != u32::from(usage.request_public_items)
        || invitations.items != u32::from(usage.request_invitation_items)
        || public.bytes.checked_add(invitations.bytes) != Some(usage.request_bytes)
    {
        return Err(StoreError::Integrity);
    }
    for (scope, expected) in [
        (Scope::Public(allocation), public),
        (Scope::Invitation(allocation), invitations),
    ] {
        same_usage(&data::scope_usage(tx, scope)?, &expected)?;
    }
    walk(
        tx,
        schema::GRANT_ORDER,
        allocation.as_bytes(),
        |order, _| {
            let row: StoredGrant = get(
                tx,
                schema::GRANTS,
                order.get(32..).ok_or(StoreError::Integrity)?,
            )?;
            let (update, decision) = crate::grants::decision(&row.update)?;
            if decision.is_none() {
                return Err(StoreError::Unsupported);
            }
            if row.allocation != allocation
                || order != schema::grant_order_key(allocation, update.kind, update.id)
            {
                return Err(StoreError::Integrity);
            }
            if update.kind == GrantKind::WRITE {
                let expected = grants.remove(&update.id).unwrap_or_else(quota::empty_usage);
                same_usage(&data::scope_usage(tx, Scope::Grant(update.id))?, &expected)?;
            }
            Ok(())
        },
    )?;
    if !grants.is_empty() {
        return Err(StoreError::Integrity);
    }
    Ok(count)
}

/// Reverse indexes must each name one real holder-backed resident or retained grant.
pub(super) fn verify_indexes(tx: &impl ReadTables) -> Result<()> {
    walk(tx, schema::EVICTABLE, b"", |key, value| {
        let suffix = key.len().checked_sub(32).ok_or(StoreError::Integrity)?;
        let id = key.get(suffix..).ok_or(StoreError::Integrity)?;
        let row: CopyMetaRow = get(tx, schema::COPY_META, id)?;
        if !value.is_empty() || !row.holder_evidence {
            return Err(StoreError::Integrity);
        }
        let expected = quota::resident_scopes(&row)?
            .into_iter()
            .map(|scope| data::evict_key(scope, &row))
            .collect::<Result<Vec<_>>>()?;
        if !expected.iter().any(|expected| expected == key) {
            return Err(StoreError::Integrity);
        }
        Ok(())
    })?;
    walk(tx, schema::USAGE, &[1], |key, bytes| {
        let id = GrantId::from_bytes(
            key.get(1..)
                .and_then(|value| value.try_into().ok())
                .ok_or(StoreError::Integrity)?,
        );
        let _: UsageRow = decode(bytes)?;
        let _: StoredGrant = get(tx, schema::GRANTS, &schema::grant_key(GrantKind::WRITE, id))?;
        Ok(())
    })
}

fn same_usage(actual: &UsageRow, expected: &UsageRow) -> Result<()> {
    if actual.items != expected.items || actual.bytes != expected.bytes {
        return Err(StoreError::Integrity);
    }
    Ok(())
}
