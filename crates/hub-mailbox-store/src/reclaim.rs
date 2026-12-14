//! Idle reclaim on a PUBLIC mailbox (owner decisions 2026-11-29, review
//! 2026-11-30).
//!
//! Days are service days (`standing.rs`): accumulated uptime, never wall
//! deltas, so a wall-clock step forward ages nobody. Two tiers, both only for
//! allocations that are not established today:
//!
//! - **Never established** (`Standing::ever_established`) after
//!   [`UNESTABLISHED_IDLE_DAYS`] unseen, and only once it holds nothing a
//!   user could need back (no resident copy, no record: 0.0.3 review, "idle
//!   cleanup never deletes unexpired mail or recovery state"): reclaimed
//!   completely. While the
//!   store has room a sign-in counts as seen, so a quiet new user who opens
//!   the app daily stays; past the pressure line only real use and
//!   deliveries count, so a fleet that only signs in goes. Its admission
//!   binding goes first, so every request for it stops at once; then its rows
//!   go in bounded turns, bulk content first (copies), grants next, records
//!   and identity last; finally its counts. A returning user enrolls again
//!   (the readmit path accepts its still-valid certificate once nothing of it
//!   is left).
//! - **Under pressure** (a budget past the pressure line), an allocation whose
//!   own devices have not been active for [`PRESSURE_IDLE_DAYS`] and that
//!   holds resident copies loses that bulk content only, and of it only the
//!   copies a device has already stored (holder evidence, the retention rule
//!   of `data::release_copy_tx`); an unheld copy is the only copy and stays
//!   until it is read or expires. Grants,
//!   roster and the tiny identity, recovery and authority records stay, so a
//!   returning user recovers with their words. This is how pressure frees
//!   space: young and unestablished data goes first, and the data of an
//!   allocation established today is never deleted for pressure (its growth
//!   is bounded by its fair share instead, `fair.rs`).
//!
//! At most `max(64, 1 % of allocations)` reclaims start per service day.
//! Replay fences of reclaimed copies stay as tombstones until they expire. A
//! private mailbox never reclaims. One job runs at a time and survives
//! restart.

use crate::rate::CATEGORIES as RATE_CATEGORIES;
use crate::transaction::WriteTransaction;
use crate::{
    ClockSample, Result, Store, StoreError, counters, data,
    quota::Scope,
    schema, standing,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId,
    provisioning::AllocationCertificate,
    storage_types::{counters::AllocationUsage, ledger::AdmissionLedger},
};

/// Idle service days before a never-established allocation is reclaimed.
pub(crate) const UNESTABLISHED_IDLE_DAYS: u64 = 21;
/// Service days without own activity before an unestablished allocation
/// loses its bulk content, and then only under pressure.
pub(crate) const PRESSURE_IDLE_DAYS: u64 = 3;
/// Reclaims started per service day at least.
const DAILY_RECLAIMS: u64 = 64;
/// The running job: the allocation (32 bytes), its mode, its stage.
const JOB: &[u8] = b"reclaim";
/// Reclaims started on one service day: day and count.
const STARTED: &[u8] = b"reclaims_started";
/// Rows one turn removes at most.
const TURN_ROWS: usize = 128;
const FULL: u8 = 0;
const BULK: u8 = 1;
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
    /// The reclaim `allocation` qualifies for on `today`, if any.
    fn reclaim_mode(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
        today: u64,
        pressure: bool,
    ) -> Result<Option<u8>> {
        // MBX-01: only inbox bodies under pressure are relieved by deleting
        // copies; another full budget never costs anyone their waiting mail.
        let bodies_pressure = crate::fair::budget_under_pressure(
            &self.config,
            &counters::global(tx)?,
            crate::fair::Budget::Bodies,
        );
        if !self.config.is_public()
            || tables::raw_get(tx, schema::ALLOCATIONS, allocation.as_bytes())?.is_none()
        {
            return Ok(None);
        }
        let Some(standing) = standing::load(tx, allocation)? else {
            return Ok(None);
        };
        if standing.established(today) {
            return Ok(None);
        }
        // With room a sign-in keeps a quiet new user seen; under pressure
        // only real use and deliveries do (`Standing::seen`).
        let usage = counters::allocation_usage(tx, allocation)?;
        // Unexpired mail and recovery state are never erased for idleness:
        // the full tier waits until its copies are read or expired and it
        // holds no record.
        if !standing.ever_established()
            && today.saturating_sub(standing.seen(pressure)) >= UNESTABLISHED_IDLE_DAYS
            && usage.resident_items == 0
            && usage.record_bytes == 0
        {
            return Ok(Some(FULL));
        }
        let bulk = usage.resident_items > 0;
        Ok(
            (bodies_pressure
                && bulk
                && today.saturating_sub(standing.active) >= PRESSURE_IDLE_DAYS)
                .then_some(BULK),
        )
    }

    /// Starts reclaiming `allocation` when it qualifies, no other reclaim is
    /// running and today's reclaim budget is not spent. True when it started.
    pub(crate) fn consider_reclaim(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<bool> {
        if !self.config.is_public() {
            return Ok(false);
        }
        let today = self.service_day(sample);
        let due = self.read(|tx| {
            let pressure = crate::fair::fill_percent(&self.config, &counters::global(tx)?)
                >= crate::fair::PRESSURE_PERCENT;
            Ok(tables::raw_get(tx, schema::MAINTENANCE, JOB)?.is_none()
                && self
                    .reclaim_mode(tx, allocation, today, pressure)?
                    .is_some())
        })?;
        if !due {
            return Ok(false);
        }
        self.write(sample, true, |tx, _| {
            if tables::raw_get(tx, schema::MAINTENANCE, JOB)?.is_some() {
                return Ok(false);
            }
            let global = counters::global(tx)?;
            let pressure =
                crate::fair::fill_percent(&self.config, &global) >= crate::fair::PRESSURE_PERCENT;
            let Some(mode) = self.reclaim_mode(tx, allocation, today, pressure)? else {
                return Ok(false);
            };
            let (day, count) = match tables::raw_get(tx, schema::META, STARTED)?.as_deref() {
                Some(bytes) => (
                    tables::u64_value(bytes.get(..8).ok_or(StoreError::Integrity)?)?,
                    tables::u64_value(bytes.get(8..).ok_or(StoreError::Integrity)?)?,
                ),
                None => (today, 0),
            };
            let count = if day == today { count } else { 0 };
            if count >= DAILY_RECLAIMS.max(u64::from(global.allocations) / 100) {
                return Ok(false);
            }
            tables::raw_put(
                tx,
                schema::META,
                STARTED,
                &[today.to_be_bytes(), (count + 1).to_be_bytes()].concat(),
            )?;
            tables::raw_put(
                tx,
                schema::MAINTENANCE,
                JOB,
                &[allocation.as_bytes().as_slice(), &[mode, 0]].concat(),
            )?;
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
        let (mode, stage) = (job.get(32).copied(), job.get(33).copied());
        if mode == Some(BULK) {
            // Bulk content only, and of it only held copies; everything else
            // stays. The walk resumes after the last copy it looked at.
            let after = job.get(34..).filter(|cursor| !cursor.is_empty());
            return self
                .write(sample, false, |tx, now| {
                    let today = u32::try_from(now / 86_400_000).map_err(|_| StoreError::Clock)?;
                    let (scanned, last) =
                        self.release_held_copies_tx(tx, allocation, after, today)?;
                    match last {
                        Some(last) if scanned == TURN_ROWS => tables::raw_put(
                            tx,
                            schema::MAINTENANCE,
                            JOB,
                            &[allocation.as_bytes().as_slice(), &[BULK, 0], &last].concat(),
                        )?,
                        _ => tables::delete(tx, schema::MAINTENANCE, JOB)?,
                    }
                    Ok(scanned)
                })
                .map(|commit| commit.into_outcome());
        }
        if stage == Some(0) {
            // Mail may have arrived since the job started: the full tier is
            // rechecked before admission goes, and stands down if it no
            // longer qualifies.
            let today = self.service_day(sample);
            let still_due = self.read(|tx| {
                let pressure = crate::fair::fill_percent(&self.config, &counters::global(tx)?)
                    >= crate::fair::PRESSURE_PERCENT;
                Ok(self.reclaim_mode(tx, allocation, today, pressure)? == Some(FULL))
            })?;
            if !still_due {
                self.write(sample, false, |tx, _| {
                    tables::delete(tx, schema::MAINTENANCE, JOB)
                })?
                .into_outcome();
                return Ok(0);
            }
            self.drop_admission(sample, allocation)?;
            self.write(sample, false, |tx, _| {
                // The request policy's index entry, while its record exists.
                self.reset_request_policy_tx(tx, allocation)?;
                tables::raw_put(
                    tx,
                    schema::MAINTENANCE,
                    JOB,
                    &[allocation.as_bytes().as_slice(), &[FULL, 1]].concat(),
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

    /// Looks at up to [`TURN_ROWS`] of the allocation's copies after `after`
    /// (an ORDER key) and releases each one a device already holds, through
    /// the one retention rule (`data::release_copy_tx`, as quota eviction
    /// does). An unheld copy is the only copy: it stays. Returns the copies
    /// looked at and the last ORDER key seen.
    fn release_held_copies_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        after: Option<&[u8]>,
        today: u32,
    ) -> Result<(usize, Option<Vec<u8>>)> {
        let copies = tables::scan_prefix(
            tx,
            schema::ORDER,
            allocation.as_bytes(),
            after,
            TURN_ROWS,
            1024 * 1024,
        )?;
        for (key, value) in &copies {
            let copy = hub_core::mailbox::ids::CopyId::from_bytes(
                value
                    .as_slice()
                    .try_into()
                    .map_err(|_| StoreError::Integrity)?,
            );
            match data::metadata(tx, copy)? {
                Some(mut row) => {
                    data::release_copy_tx(tx, &mut row, data::Release::Evict { today })?;
                }
                None => tables::delete(tx, schema::ORDER, key)?,
            }
        }
        Ok((copies.len(), copies.last().map(|(key, _)| key.clone())))
    }

    /// Removes up to [`TURN_ROWS`] of the allocation's copies: each releases
    /// its charges, and its replay fence stays as a tombstone until it expires.
    /// Only the full tier calls this, and only once its admission is gone and
    /// it was rechecked to hold no resident copy.
    fn reclaim_copies_tx(&self, tx: &WriteTransaction, allocation: AllocationId) -> Result<usize> {
        let copies = tables::scan_prefix(
            tx,
            schema::ORDER,
            allocation.as_bytes(),
            None,
            TURN_ROWS,
            1024 * 1024,
        )?;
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
        Ok(copies.len())
    }

    /// Removes up to [`TURN_ROWS`] of the allocation's rows: bulk content
    /// first, grants next, records and identity last. The last turn releases
    /// its counts and ends the job.
    fn reclaim_rows_tx(&self, tx: &WriteTransaction, allocation: AllocationId) -> Result<usize> {
        let id = allocation.as_bytes();
        let copies = self.reclaim_copies_tx(tx, allocation)?;
        if copies > 0 {
            return Ok(copies);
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
                    for category in RATE_CATEGORIES {
                        delete_prefix(
                            tx,
                            schema::RATES,
                            &[&[category][..], &scope].concat(),
                            TURN_ROWS,
                        )?;
                    }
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
            (schema::USAGE, own.clone()),
        ];
        for scope in [
            own,
            Scope::Allocation(allocation).key(),
            Scope::Public(allocation).key(),
            Scope::Invitation(allocation).key(),
            Scope::Requests(allocation).key(),
        ] {
            prefixed.push((schema::USAGE, scope.clone()));
            // Rate rows are keyed `category || scope`.
            for category in RATE_CATEGORIES {
                prefixed.push((schema::RATES, [&[category][..], &scope].concat()));
            }
        }
        prefixed.push((schema::USAGE, crate::grants::usage_key(allocation)));
        for name in MAINTENANCE_PREFIXES {
            prefixed.push((schema::MAINTENANCE, [name, id].concat()));
        }
        // Records and identity last.
        for table in [
            schema::RECORD_CANDIDATES,
            schema::RECORD_GC,
            schema::RECORD_RETIRED,
            schema::RECORD_PAGES,
            schema::RECORD_HEADS,
            schema::RECORD_POINTERS,
            schema::ACTIVATIONS,
            schema::SLOTS,
            schema::REMOVED_SLOTS,
            schema::SLOT_COUNTS,
            schema::STANDING,
        ] {
            prefixed.push((table, id.to_vec()));
        }
        for (table, prefix) in prefixed {
            removed += delete_prefix(tx, table, &prefix, TURN_ROWS - removed)?;
            if removed == TURN_ROWS {
                return Ok(removed);
            }
        }
        // Nothing of it is left: release its counts.
        let usage: AllocationUsage =
            tables::get(tx, schema::ALLOCATION_USAGE, id)?.unwrap_or_else(AllocationUsage::empty);
        if usage.resident_items != 0 || usage.resident_bytes != 0 || usage.request_bytes != 0 {
            return Err(StoreError::Integrity);
        }
        let mut global = counters::global(tx)?;
        crate::fair::track_records(&mut global, usage.record_bytes, 0)?;
        global.control_bytes = global
            .control_bytes
            .checked_sub(usage.control_bytes)
            .ok_or(StoreError::Integrity)?;
        global.record_bytes = global
            .record_bytes
            .checked_sub(usage.record_bytes)
            .ok_or(StoreError::Integrity)?;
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
