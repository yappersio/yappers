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
/// holders and the fair-share excess exact. Admission is checked before, by
/// the record policy, which credits a replacement's temporary overlap.
pub(crate) fn set_record_bytes(
    global: &mut GlobalUsage,
    usage: &mut AllocationUsage,
    value: u64,
) -> Result<()> {
    crate::fair::track_records(global, usage.record_bytes, value)?;
    usage.record_bytes = value;
    Ok(())
}

impl Store {
    /// How full a public mailbox is, for the signup work floor; None when
    /// private (no public defences).
    pub(crate) fn signup_fill(&self) -> Result<Option<crate::work_floor::Fill>> {
        use redb::ReadableDatabase;
        if !self.config.is_public() {
            return Ok(None);
        }
        Ok(Some(crate::work_floor::Fill {
            percent: crate::fair::fill_percent(&self.config, &global(&self.db.begin_read()?)?),
            min_bits: self.config.signup_min_bits,
        }))
    }

    /// Whether a new allocation can be admitted: below the labelled sanity
    /// bound on their number, and (public) while the control budget an empty
    /// allocation draws on is below the pressure line, since a new
    /// allocation is unestablished and would be refused past it.
    pub(crate) fn new_allocation_room(&self) -> Result<bool> {
        use redb::ReadableDatabase;
        let global = global(&self.db.begin_read()?)?;
        Ok(global.allocations < crate::config::MAX_ALLOCATIONS
            && (!self.config.is_public()
                || !crate::fair::under_pressure(
                    global.control_bytes,
                    crate::fair::Budget::Control.total(&self.config),
                )))
    }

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
        if new > old && own.control_bytes > self.config.control_bytes_per_allocation {
            return Err(StoreError::Quota);
        }
        // SRV-02: under pressure only established allocations grow.
        crate::fair::admit(
            tx,
            crate::fair::Budget::Control,
            total.control_bytes,
            id,
            own.control_bytes
                .checked_add(old)
                .and_then(|value| value.checked_sub(new))
                .ok_or(StoreError::Integrity)?,
            own.control_bytes,
        )?;
        put_global(tx, &total)?;
        put_allocation_usage(tx, id, &own)
    }
}
