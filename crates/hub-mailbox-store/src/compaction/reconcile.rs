//! Stopped semantic reconciliation uses bounded pages and one allocation at a time.

mod copies;
mod grants;
mod records;

use crate::{
    Result, StoreConfig, StoreError, counters, schema, slots,
    tables::{self, ReadTables},
};
use hub_core::{
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body},
    mailbox::{
        ids::{AllocationId, CopyId},
        storage_types::{
            counters::AllocationUsage,
            ledger::{AdmissionLedger, FloorDecision},
            slots::AllocationControlRow,
        },
    },
};
use redb::ReadableDatabase;

/// No repairs occur here: an uncertain or inconsistent image cannot be certified.
pub(super) fn verify<D: ReadableDatabase>(
    message: &D,
    ledger: &D,
    config: &StoreConfig,
) -> Result<()> {
    verify_inner(message, ledger, config).map_err(semantic_error)
}

fn verify_inner<D: ReadableDatabase>(message: &D, ledger: &D, config: &StoreConfig) -> Result<()> {
    let tx = message.begin_read()?;
    let ledger = ledger.begin_read()?;
    let mut allocations = 0_u64;
    let mut bodies = 0_u64;
    let mut control = 0_u64;
    let mut record_bytes = 0_u64;
    let mut record_allocations = 0_u64;
    // Per allocation: its usage row and its resident copies, for the
    // replay-fence and fair-share checks below.
    let mut usages = std::collections::BTreeMap::new();
    walk(&tx, schema::ALLOCATIONS, b"", |key, bytes| {
        let allocation =
            AllocationId::from_bytes(key.try_into().map_err(|_| StoreError::Integrity)?);
        let row: AllocationControlRow = decode(bytes)?;
        let roster = row.roster.decode()?;
        if roster.allocation != allocation {
            return Err(StoreError::Integrity);
        }
        hub_crypto::mailbox::verify_roster(
            &roster,
            config.service_key,
            config.store_id,
            allocation,
        )
        .map_err(|_| StoreError::Integrity)?;
        let floor: AdmissionLedger = get(&ledger, schema::ADMISSION_LEDGER, key)?;
        if floor
            .check_roster(&row.roster)
            .map_err(|_| StoreError::Integrity)?
            != FloorDecision::Current
        {
            return Err(StoreError::Integrity);
        }
        let usage: AllocationUsage = get(&tx, schema::ALLOCATION_USAGE, key)?;
        add(&mut allocations, 1)?;
        let resident = copies::verify(&tx, allocation, &usage)?;
        add(&mut bodies, resident)?;
        let grant_charge = grants::verify(&tx, allocation, config.store_id)?;
        let slot_charge = slots::control_charge(&tx, allocation, Some(&row))?;
        if usage.control_bytes
            != slot_charge
                .checked_add(grant_charge)
                .ok_or(StoreError::Integrity)?
        {
            return Err(StoreError::Integrity);
        }
        records::verify(&tx, allocation, &usage)?;
        add(&mut control, usage.control_bytes)?;
        add(&mut record_bytes, usage.record_bytes)?;
        if usage.record_bytes > 0 {
            record_allocations = record_allocations
                .checked_add(1)
                .ok_or(StoreError::Integrity)?;
        }
        usages.insert(allocation, (usage, resident));
        Ok(())
    })?;
    let mut observed_bodies = 0;
    let mut resident_body_bytes = 0_u64;
    walk(&tx, schema::COPY_META, b"", |key, bytes| {
        let row: hub_core::mailbox::storage_types::data_rows::CopyMetaRow = decode(bytes)?;
        if row.header.decode()?.copy_id.as_bytes() != key {
            return Err(StoreError::Integrity);
        }
        if tables::raw_get(&tx, schema::ALLOCATIONS, row.allocation.as_bytes())?.is_none() {
            return Err(StoreError::Integrity);
        }
        add(&mut resident_body_bytes, row.charged_bytes)?;
        add(&mut observed_bodies, 1)
    })?;
    if observed_bodies != bodies {
        return Err(StoreError::Integrity);
    }
    let mut physical_bodies = 0;
    walk(&tx, schema::COPY_BODIES, b"", |key, _| {
        if tables::raw_get(&tx, schema::COPY_META, key)?.is_none() {
            return Err(StoreError::Integrity);
        }
        add(&mut physical_bodies, 1)
    })?;
    if physical_bodies != bodies {
        return Err(StoreError::Integrity);
    }
    let mut terminals = bodies;
    let mut previous_terminal = None;
    walk(&tx, schema::TOMBSTONES, b"", |key, value| {
        if key.len() != 64 {
            return Err(StoreError::Integrity);
        }
        let id = CopyId::from_bytes(
            key.get(..32)
                .ok_or(StoreError::Integrity)?
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        if previous_terminal == Some(id) {
            return Err(StoreError::Integrity);
        }
        previous_terminal = Some(id);
        // A tombstone may outlive its reclaimed allocation; it then counts
        // store-wide only.
        let owner = AllocationId::from_bytes(
            key.get(32..)
                .ok_or(StoreError::Integrity)?
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        if let Some((_, resident)) = usages.get_mut(&owner) {
            add(resident, 1)?;
        }
        let deadline = tables::u64_value(value)?;
        if tables::raw_get(&tx, schema::COPY_META, id.as_bytes())?.is_some()
            || tables::raw_get(
                &tx,
                schema::EXPIRY,
                &schema::expiry_key(crate::data::fence(deadline)?, id, 1),
            )?
            .is_none()
        {
            return Err(StoreError::Integrity);
        }
        add(&mut terminals, 1)
    })?;
    for table in [
        schema::ALLOCATION_USAGE,
        schema::SLOTS,
        schema::REMOVED_SLOTS,
        schema::SLOT_COUNTS,
        schema::ORDER,
        schema::GRANT_ORDER,
        schema::RECORD_POINTERS,
        schema::RECORD_HEADS,
        schema::RECORD_CANDIDATES,
        schema::RECORD_GC,
        schema::RECORD_RETIRED,
        schema::RECORD_PAGES,
    ] {
        walk(&tx, table, b"", |key, _| {
            let allocation = key.get(..32).ok_or(StoreError::Integrity)?;
            if tables::raw_get(&tx, schema::ALLOCATIONS, allocation)?.is_none() {
                return Err(StoreError::Integrity);
            }
            Ok(())
        })?;
    }
    copies::verify_indexes(&tx)?;
    grants::verify_indexes(&tx)?;
    records::verify_indexes(&tx)?;
    crate::pools::verify_index(&tx)?;
    // The store-wide request reserve equals every allocation's own charge.
    if crate::pools::total(&tx)? != crate::pools::sum_usage(&tx)? {
        return Err(StoreError::Integrity);
    }
    let global = counters::global(&tx)?;
    // Every allocation's fences are its resident copies plus its tombstones,
    // and the fair-share excess counts follow from the usage rows.
    if usages
        .values()
        .any(|(usage, fences)| usage.terminal_entries != *fences)
    {
        return Err(StoreError::Integrity);
    }
    let mut recounted = global.clone();
    crate::fair::recount(
        config,
        &mut recounted,
        usages.values().map(|(usage, _)| usage),
    )?;
    if recounted != global {
        return Err(StoreError::Integrity);
    }
    if u64::from(global.allocations) != allocations
        || global.control_bytes != control
        || global.record_bytes != record_bytes
        || u64::from(global.record_allocations) != record_allocations
        || global.resident_body_bytes != resident_body_bytes
        || global.terminal_entries != terminals
        || global.terminal_bytes
            != terminals
                .checked_mul(crate::quota::TERMINAL_BYTES)
                .ok_or(StoreError::Integrity)?
    {
        return Err(StoreError::Integrity);
    }
    Ok(())
}

pub(super) fn walk(
    tx: &impl ReadTables,
    table: schema::BytesTable,
    prefix: &[u8],
    mut visit: impl FnMut(&[u8], &[u8]) -> Result<()>,
) -> Result<()> {
    let mut after: Option<Vec<u8>> = None;
    loop {
        let rows = tables::scan_prefix(tx, table, prefix, after.as_deref(), 128, 1024 * 1024)?;
        if rows.is_empty() {
            return Ok(());
        }
        for (key, value) in &rows {
            visit(key, value)?;
        }
        after = rows.last().map(|(key, _)| key.clone());
    }
}

pub(super) fn decode<T: CanonicalBody>(bytes: &[u8]) -> Result<T> {
    decode_canonical_body(bytes).map_err(|error| semantic_error(error.into()))
}

pub(super) fn get<T: CanonicalBody>(
    tx: &impl ReadTables,
    table: schema::BytesTable,
    key: &[u8],
) -> Result<T> {
    tables::get(tx, table, key)
        .map_err(semantic_error)?
        .ok_or(StoreError::Integrity)
}

pub(super) fn add(total: &mut u64, value: u64) -> Result<()> {
    *total = total.checked_add(value).ok_or(StoreError::Integrity)?;
    Ok(())
}

fn semantic_error(error: StoreError) -> StoreError {
    match error {
        StoreError::Canonical(CanonicalWireError::Unknown(_)) => StoreError::Unsupported,
        StoreError::Canonical(_) => StoreError::Integrity,
        error => error,
    }
}
