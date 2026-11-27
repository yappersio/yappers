//! Atomic shared charges; private counters preserve all unknown even fields.

use crate::transaction::WriteTransaction;
use crate::{
    Result, Store, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId,
    storage_types::counters::{AllocationUsage, GlobalUsage},
};

pub(crate) fn global(tx: &impl ReadTables) -> Result<GlobalUsage> {
    tables::get(tx, schema::META, b"usage")?.ok_or(StoreError::Integrity)
}
pub(crate) fn put_global(tx: &WriteTransaction, value: &GlobalUsage) -> Result<()> {
    tables::put(tx, schema::META, b"usage", value)
}
pub(crate) fn allocation_usage(tx: &impl ReadTables, id: AllocationId) -> Result<AllocationUsage> {
    match tables::get(tx, schema::ALLOCATION_USAGE, id.as_bytes())? {
        Some(usage) => Ok(usage),
        None if tables::raw_get(tx, schema::ALLOCATIONS, id.as_bytes())?.is_none() => {
            Ok(AllocationUsage::empty())
        }
        None => Err(StoreError::Integrity),
    }
}
pub(crate) fn put_allocation_usage(
    tx: &WriteTransaction,
    id: AllocationId,
    value: &AllocationUsage,
) -> Result<()> {
    tables::put(tx, schema::ALLOCATION_USAGE, id.as_bytes(), value)
}
/// Sets one allocation's charged record bytes and keeps the number of record
/// holders exact, so empty allocations never dilute the fair share.
pub(crate) fn set_record_bytes(
    global: &mut GlobalUsage,
    usage: &mut AllocationUsage,
    value: u64,
) -> Result<()> {
    let was = usage.record_bytes > 0;
    let is = value > 0;
    usage.record_bytes = value;
    match (was, is) {
        (false, true) => {
            global.record_allocations = global
                .record_allocations
                .checked_add(1)
                .ok_or(StoreError::Integrity)?;
        }
        (true, false) => {
            global.record_allocations = global
                .record_allocations
                .checked_sub(1)
                .ok_or(StoreError::Integrity)?;
        }
        _ => {}
    }
    Ok(())
}

impl Store {
    pub(crate) fn change_control_charge(
        &self,
        tx: &WriteTransaction,
        id: AllocationId,
        old: u64,
        new: u64,
    ) -> Result<()> {
        let mut total = global(tx)?;
        let mut own = allocation_usage(tx, id)?;
        total.control_bytes = total
            .control_bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(new))
            .ok_or(StoreError::Integrity)?;
        own.control_bytes = own
            .control_bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(new))
            .ok_or(StoreError::Integrity)?;
        if new > old && total.control_bytes > self.config.control_bytes {
            return Err(StoreError::Full);
        }
        if new > old && own.control_bytes > self.config.control_bytes_per_allocation {
            return Err(StoreError::Quota);
        }
        put_global(tx, &total)?;
        put_allocation_usage(tx, id, &own)
    }
}
