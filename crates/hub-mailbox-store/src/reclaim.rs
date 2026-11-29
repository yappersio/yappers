//! Idle reclaim on a PUBLIC mailbox (owner decision 2026-11-29).
//!
//! An installed allocation with no active grant (no friend can write to it)
//! whose devices have not signed in for [`IDLE_RECLAIM_DAYS`] is reclaimed:
//! its admission binding goes first, so every request for it stops at once,
//! then its rows go in bounded turns, and finally its counts and its
//! fair-share floors are released. Abandoned and Sybil allocations therefore
//! hold no capacity forever; a returning user enrolls again (the readmit path
//! accepts its still-valid certificate once nothing of it is left).
//!
//! Replay fences of its accepted copies are kept as tombstones until they
//! expire, so a retried copy is still recognized. A private mailbox never
//! reclaims. One allocation is reclaimed at a time; the job survives restart.

use crate::transaction::WriteTransaction;
use crate::{
    ClockSample, Result, Store, StoreError, counters, data,
    quota::Scope,
    schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId,
    provisioning::AllocationCertificate,
    storage_types::{
        control_rows::ControlUsage, counters::AllocationUsage, ledger::AdmissionLedger,
        slots::SlotRecord,
    },
};

/// Days without any device signing in before an allocation with no active
/// grant is reclaimed.
pub(crate) const IDLE_RECLAIM_DAYS: u32 = 90;
const DAY_MS: u64 = 86_400_000;
/// The running job: the allocation (32 bytes), then 1 once its admission
/// binding is gone.
const JOB: &[u8] = b"reclaim";
/// Rows one turn removes at most.
const TURN_ROWS: usize = 128;
/// Per-allocation maintenance rows, all keyed `name || allocation ...`.
const MAINTENANCE_PREFIXES: [&[u8]; 7] = [
    b"clear",
    b"blocked",
    b"find",
    b"audit",
    b"current-scan",
    b"removed-scan",
    b"waiting-slots",
];

impl Store {
    /// Whether `allocation` may be reclaimed now: a public mailbox, an
    /// installed allocation, no active grant, at least one device, and no
    /// device seen for [`IDLE_RECLAIM_DAYS`].
    fn reclaimable(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        now: u64,
    ) -> Result<bool> {
        if !self.config.is_public()
            || tables::raw_get(tx, schema::ALLOCATIONS, allocation.as_bytes())?.is_none()
        {
            return Ok(false);
        }
        let grants: Option<ControlUsage> =
            tables::get(tx, schema::USAGE, &crate::grants::usage_key(allocation))?;
        if grants.is_some_and(|usage| usage.active > 0) {
            return Ok(false);
        }
        let today = u32::try_from(now / DAY_MS).map_err(|_| StoreError::Clock)?;
        let slots = tables::scan_prefix(
            tx,
            schema::SLOTS,
            allocation.as_bytes(),
            None,
            64,
            4 * 1024 * 1024,
        )?;
        if slots.is_empty() {
            return Ok(false);
        }
        for (_, bytes) in slots {
            let slot: SlotRecord = hub_core::codec::decode_canonical_body(&bytes)?;
            if slot.last_seen_day.saturating_add(IDLE_RECLAIM_DAYS) > today {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Starts reclaiming `allocation` when it qualifies and no other reclaim
    /// is running. True when it started.
    pub(crate) fn consider_reclaim(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<bool> {
        let now = self.time(sample, false)?;
        let due = self.read(|tx| {
            Ok(tables::raw_get(tx, schema::MAINTENANCE, JOB)?.is_none()
                && self.reclaimable(tx, allocation, now)?)
        })?;
        if !due {
            return Ok(false);
        }
        self.write(sample, true, |tx, now| {
            if tables::raw_get(tx, schema::MAINTENANCE, JOB)?.is_some()
                || !self.reclaimable(tx, allocation, now)?
            {
                return Ok(false);
            }
            tables::raw_put(tx, schema::MAINTENANCE, JOB, allocation.as_bytes())?;
            Ok(true)
        })
        .map(|commit| commit.into_outcome())
    }

    /// Whether `allocation` is being reclaimed.
    pub(crate) fn reclaiming(&self, allocation: AllocationId) -> Result<bool> {
        self.read(|tx| {
            Ok(tables::raw_get(tx, schema::MAINTENANCE, JOB)?
                .is_some_and(|job| job.get(..32) == Some(allocation.as_bytes().as_slice())))
        })
    }

    /// Whether a reclaim job is running.
    pub(crate) fn reclaim_pending(&self) -> Result<bool> {
        self.read(|tx| Ok(tables::raw_get(tx, schema::MAINTENANCE, JOB)?.is_some()))
    }

    /// One bounded reclaim turn; the rows it removed (zero with no job).
    pub(crate) fn reclaim_turn(&self, sample: ClockSample) -> Result<usize> {
        let Some(job) = self.read(|tx| tables::raw_get(tx, schema::MAINTENANCE, JOB))? else {
            return Ok(0);
        };
        let allocation = AllocationId::from_bytes(
            job.get(..32)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or(StoreError::Integrity)?,
        );
        if job.len() == 32 {
            self.drop_admission(sample, allocation)?;
            self.write(sample, false, |tx, _| {
                // The request policy's index entry, while its record exists.
                self.reset_request_policy_tx(tx, allocation)?;
                tables::raw_put(
                    tx,
                    schema::MAINTENANCE,
                    JOB,
                    &[allocation.as_bytes().as_slice(), &[1]].concat(),
                )
            })?
            .into_outcome();
            return Ok(1);
        }
        self.write(sample, false, |tx, _| self.reclaim_rows_tx(tx, allocation))
            .map(|commit| commit.into_outcome())
    }

    /// Removes the admission binding, certificate and account binding, so
    /// every request for the allocation stops, and the same seed can enroll
    /// again once its rows are gone.
    fn drop_admission(&self, sample: ClockSample, allocation: AllocationId) -> Result<()> {
        let _guard = self.lock_writer()?;
        self.ledger_write_locked(sample, false, |tx, _| {
            let certificate: Option<AllocationCertificate> =
                tables::get(tx, schema::CERTIFICATES, allocation.as_bytes())?;
            if let Some(account) = certificate.and_then(|certificate| certificate.ext.account)
                && tables::get::<AdmissionLedger>(
                    tx,
                    schema::ACCOUNT_ALLOCATIONS,
                    account.as_bytes(),
                )?
                .is_some_and(|bound| bound.allocation == allocation)
            {
                tables::delete(tx, schema::ACCOUNT_ALLOCATIONS, account.as_bytes())?;
            }
            tables::delete(tx, schema::CERTIFICATES, allocation.as_bytes())?;
            tables::delete(tx, schema::ADMISSION_LEDGER, allocation.as_bytes())
        })?
        .into_outcome();
        Ok(())
    }

    /// Removes up to [`TURN_ROWS`] of the allocation's rows, first stage
    /// first; the last turn releases its counts and ends the job.
    fn reclaim_rows_tx(&self, tx: &WriteTransaction, allocation: AllocationId) -> Result<usize> {
        let id = allocation.as_bytes();
        // Copies first: each releases its charges; its replay fence stays as
        // a tombstone until it expires.
        let copies = tables::scan_prefix(tx, schema::ORDER, id, None, TURN_ROWS, 1024 * 1024)?;
        if !copies.is_empty() {
            for (key, value) in &copies {
                let copy = hub_core::mailbox::ids::CopyId::from_bytes(
                    value
                        .as_slice()
                        .try_into()
                        .map_err(|_| StoreError::Integrity)?,
                );
                match data::metadata(tx, copy)? {
                    Some(row) => data::terminalize_copy_tx(tx, &row, false)?,
                    None => tables::delete(tx, schema::ORDER, key)?,
                }
            }
            return Ok(copies.len());
        }
        // Grants: each row, its index entry and its writer's own scopes.
        let grants = tables::scan_prefix(tx, schema::GRANT_ORDER, id, None, TURN_ROWS, 64 * 1024)?;
        if !grants.is_empty() {
            for (key, _) in &grants {
                let grant = key.get(32..).ok_or(StoreError::Integrity)?;
                if let Some(raw) = grant.get(2..18) {
                    let grant_id = hub_core::mailbox::ids::GrantId::from_bytes(
                        raw.try_into().map_err(|_| StoreError::Integrity)?,
                    );
                    let scope = Scope::Grant(grant_id).key();
                    delete_prefix(tx, schema::USAGE, &scope, TURN_ROWS)?;
                    delete_prefix(tx, schema::RATES, &scope, TURN_ROWS)?;
                }
                tables::delete(tx, schema::GRANTS, grant)?;
                tables::delete(tx, schema::GRANT_ORDER, key)?;
            }
            return Ok(grants.len());
        }
        let own = [&[2_u8][..], id].concat();
        let mut removed = 0;
        let mut prefixed: Vec<(schema::BytesTable, Vec<u8>)> = vec![
            (schema::PENDING_WAKES, id.to_vec()),
            (schema::RECORD_PAGES, id.to_vec()),
            (schema::RECORD_HEADS, id.to_vec()),
            (schema::RECORD_CANDIDATES, id.to_vec()),
            (schema::RECORD_GC, id.to_vec()),
            (schema::RECORD_RETIRED, id.to_vec()),
            (schema::RECORD_POINTERS, id.to_vec()),
            (schema::ACTIVATIONS, id.to_vec()),
            (schema::SLOTS, id.to_vec()),
            (schema::REMOVED_SLOTS, id.to_vec()),
            (schema::SLOT_COUNTS, id.to_vec()),
            (schema::USAGE, own.clone()),
            (schema::RATES, own),
        ];
        for scope in [
            Scope::Allocation(allocation),
            Scope::Public(allocation),
            Scope::Invitation(allocation),
            Scope::Requests(allocation),
        ] {
            prefixed.push((schema::USAGE, scope.key()));
            prefixed.push((schema::RATES, scope.key()));
        }
        prefixed.push((schema::USAGE, crate::grants::usage_key(allocation)));
        for name in MAINTENANCE_PREFIXES {
            prefixed.push((schema::MAINTENANCE, [name, id].concat()));
        }
        for (table, prefix) in prefixed {
            removed += delete_prefix(tx, table, &prefix, TURN_ROWS - removed)?;
            if removed == TURN_ROWS {
                return Ok(removed);
            }
        }
        // Nothing of it is left: release its counts and its floors.
        let usage: AllocationUsage =
            tables::get(tx, schema::ALLOCATION_USAGE, id)?.unwrap_or_else(AllocationUsage::empty);
        if usage.resident_items != 0 || usage.resident_bytes != 0 || usage.request_bytes != 0 {
            return Err(StoreError::Integrity);
        }
        let mut global = counters::global(tx)?;
        crate::fair::forget(tx, &mut global, &usage)?;
        global.control_bytes = global
            .control_bytes
            .checked_sub(usage.control_bytes)
            .ok_or(StoreError::Integrity)?;
        global.record_bytes = global
            .record_bytes
            .checked_sub(usage.record_bytes)
            .ok_or(StoreError::Integrity)?;
        if usage.record_bytes > 0 {
            global.record_allocations = global
                .record_allocations
                .checked_sub(1)
                .ok_or(StoreError::Integrity)?;
        }
        global.allocations = global
            .allocations
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?;
        counters::put_global(tx, &global)?;
        tables::delete(tx, schema::ALLOCATION_USAGE, id)?;
        tables::delete(tx, schema::ALLOCATIONS, id)?;
        tables::delete(tx, schema::MAINTENANCE, JOB)?;
        Ok(removed + 1)
    }
}

/// Deletes at most `limit` rows of `table` under `prefix`; the rows removed.
fn delete_prefix(
    tx: &WriteTransaction,
    table: schema::BytesTable,
    prefix: &[u8],
    limit: usize,
) -> Result<usize> {
    if limit == 0 {
        return Ok(0);
    }
    let rows = tables::scan_prefix(tx, table, prefix, None, limit, 4 * 1024 * 1024)?;
    for (key, _) in &rows {
        tables::delete(tx, table, key)?;
    }
    Ok(rows.len())
}

#[cfg(test)]
mod tests;
