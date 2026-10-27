//! Grant ownership, exact usage and cached commitments are verified in bounded pages.

use super::*;
use hub_core::mailbox_next::{
    ids::StoreId,
    storage_types::control_rows::{ControlUsage, StoredGrant},
};

pub(super) fn verify(
    tx: &impl ReadTables,
    allocation: AllocationId,
    store: StoreId,
) -> Result<u64> {
    let key = crate::grants::usage_key(allocation);
    let usage: Option<ControlUsage> = tables::get(tx, schema::USAGE, &key)?;
    let mut active = 0_u64;
    let mut retired = 0_u64;
    let mut charged = 0_u64;
    let mut framed = 0_u64;
    walk(
        tx,
        schema::GRANT_ORDER,
        allocation.as_bytes(),
        |order, value| {
            if !value.is_empty() {
                return Err(StoreError::Integrity);
            }
            let row: StoredGrant = get(
                tx,
                schema::GRANTS,
                order.get(32..).ok_or(StoreError::Integrity)?,
            )?;
            let (update, decision) = crate::grants::decision(&row.update)?;
            let (_, enabled) = decision.ok_or(StoreError::Unsupported)?;
            if row.allocation != allocation
                || order != schema::grant_order_key(allocation, update.kind, update.id)
            {
                return Err(StoreError::Integrity);
            }
            add(if enabled { &mut active } else { &mut retired }, 1)?;
            add(&mut charged, crate::grants::grant_charge(&row)?)?;
            add(
                &mut framed,
                u64::from(crate::grants::digest::framed_length(row.update.as_bytes())?),
            )
        },
    )?;
    let Some(usage) = usage else {
        if active != 0 || retired != 0 || charged != 0 {
            return Err(StoreError::Integrity);
        }
        return Ok(0);
    };
    if active != u64::from(usage.active)
        || retired != u64::from(usage.retired)
        || charged != usage.bytes
        || framed != u64::from(usage.digest_bytes)
    {
        return Err(StoreError::Integrity);
    }
    let mut digest = crate::grants::digest::start(store, allocation, &usage)?;
    let actual = loop {
        if let Some(hash) = crate::grants::digest::step(tx, &mut digest)? {
            break hash;
        }
    };
    if usage.digest.is_some_and(|cached| cached != actual) {
        return Err(StoreError::Integrity);
    }
    charged
        .checked_add(
            u64::try_from(ControlUsage::MAX_BODY_BYTES + key.len())
                .map_err(|_| StoreError::Integrity)?,
        )
        .ok_or(StoreError::Integrity)
}

pub(super) fn verify_indexes(tx: &impl ReadTables) -> Result<()> {
    walk(tx, schema::GRANTS, b"", |key, bytes| {
        let row: StoredGrant = decode(bytes)?;
        let (update, decision) = crate::grants::decision(&row.update)?;
        if decision.is_none() {
            return Err(StoreError::Unsupported);
        }
        if key != schema::grant_key(update.kind, update.id)
            || tables::raw_get(tx, schema::ALLOCATIONS, row.allocation.as_bytes())?.is_none()
            || tables::raw_get(
                tx,
                schema::GRANT_ORDER,
                &schema::grant_order_key(row.allocation, update.kind, update.id),
            )?
            .is_none()
        {
            return Err(StoreError::Integrity);
        }
        Ok(())
    })
}
