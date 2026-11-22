//! Cleanup instead of caps (owner decision 2026-11-22): bounded maintenance
//! reclaims the cost counters of past buckets (`work_floor.rs`), the age
//! rows of senders unseen for 30 days (a front scan of their last-day
//! index), the pre-2026-11-22 shared counter rows once, and every
//! allocation that signed up but never activated within
//! [`UNACTIVATED_RETENTION_DAYS`].
//!
//! A fresh enrollment writes one `ENROLLED_DAY` row keyed by its UTC day, so
//! the due ones sort first and a turn reads only those. An allocation that
//! activated keeps everything; its row alone goes. One that never did loses
//! its certificate, admission binding and account binding, so it holds no
//! store state at all, and the same seed can sign up again later. Activation
//! and this reclaim both run under the writer lock, so neither can interleave
//! with the other.

use crate::transaction::WriteTransaction;
use crate::work_floor::{self, ENROLLED_DAY, SWEEP_ROWS};
use crate::{
    ClockSample, MaintenanceOutcome, Result, Store, StoreError, counters, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId,
    provisioning::{AllocationCertificate, RootSlotRoster},
    storage_types::ledger::AdmissionLedger,
};
use redb::ReadableDatabase;

/// Days a signed-up allocation may stay unactivated before it is reclaimed.
pub(crate) const UNACTIVATED_RETENTION_DAYS: u64 = 7;

/// Whether the front of any `(tag, current)` in `table` holds a past bucket.
fn stale(tx: &impl ReadTables, table: schema::BytesTable, tags: &[(u8, u64)]) -> Result<bool> {
    for &(tag, current) in tags {
        if let Some((key, _)) = tables::scan_prefix(tx, table, &[tag], None, 1, 1024)?.first()
            && work_floor::key_bucket(key)? < current
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Marks a finished one-time removal of the pre-2026-11-22 counter rows.
const LEGACY_CLEARED: &[u8] = b"legacy-limits-cleared";
/// The old shared counters: ledger keys, then `RATES` prefixes of the old
/// per-target stranger budgets (`[3] || Scope::Public/Invitation`).
const LEGACY_LEDGER_KEYS: [&[u8]; 3] = [b"enrolled", b"store/day", b"endpoint/"];
const LEGACY_RATE_PREFIXES: [&[u8]; 2] = [&[3, 3], &[3, 4]];

/// Removes at most `budget` rows under `prefixes` from `table`; the flag in
/// `flags` marks the finished removal. Returns the rows removed and whether
/// more remain.
fn clear_legacy(
    tx: &WriteTransaction,
    table: schema::BytesTable,
    prefixes: &[&[u8]],
    flags: schema::BytesTable,
    budget: usize,
) -> Result<(usize, bool)> {
    let mut removed = 0;
    for prefix in prefixes {
        let left = budget.saturating_sub(removed);
        let rows = tables::scan_prefix(tx, table, prefix, None, left + 1, 64 * 1024)?;
        for (key, _) in rows {
            if removed == budget {
                return Ok((removed, true));
            }
            tables::delete(tx, table, &key)?;
            removed += 1;
        }
    }
    tables::raw_put(tx, flags, LEGACY_CLEARED, &[1])?;
    Ok((removed, false))
}

/// The enrollment day at or before which an unactivated allocation is due:
/// a full `UNACTIVATED_RETENTION_DAYS` after the end of its enrollment day.
fn enrollment_cutoff(now: u64) -> u64 {
    (now / work_floor::DAY_MS).saturating_sub(UNACTIVATED_RETENTION_DAYS + 1)
}

impl Store {
    /// One bounded cleanup turn. Nothing is written while nothing is due.
    pub(crate) fn limits_turn(&self, sample: ClockSample) -> Result<MaintenanceOutcome> {
        let now = self.time(sample, true)?;
        let mut outcome = MaintenanceOutcome::default();
        let message_due = self.read(|tx| {
            Ok(stale(tx, schema::RATES, &work_floor::request_tags(now))?
                || stale(tx, schema::RATES, &work_floor::age_tags(now))?
                || tables::raw_get(tx, schema::MAINTENANCE, LEGACY_CLEARED)?.is_none())
        })?;
        if message_due {
            let (removed, more) = self
                .write(sample, true, |tx, now| {
                    let (counters, more_counters) = work_floor::sweep(
                        tx,
                        schema::RATES,
                        &work_floor::request_tags(now),
                        SWEEP_ROWS,
                    )?;
                    let (ages, more_ages) = work_floor::sweep_ages(tx, now, SWEEP_ROWS)?;
                    let (legacy, more_legacy) =
                        if tables::raw_get(tx, schema::MAINTENANCE, LEGACY_CLEARED)?.is_none() {
                            clear_legacy(
                                tx,
                                schema::RATES,
                                &LEGACY_RATE_PREFIXES,
                                schema::MAINTENANCE,
                                SWEEP_ROWS,
                            )?
                        } else {
                            (0, false)
                        };
                    Ok((
                        counters + ages + legacy,
                        more_counters || more_ages || more_legacy,
                    ))
                })?
                .into_outcome();
            outcome.processed += removed;
            outcome.more_due_work |= more;
        }
        let ledger_due = {
            let tx = self.ledger.begin_read()?;
            stale(&tx, schema::SIGNUP_COUNTS, &work_floor::signup_tags(now))?
                || stale(
                    &tx,
                    schema::SIGNUP_COUNTS,
                    &[(ENROLLED_DAY, enrollment_cutoff(now).saturating_add(1))],
                )?
                || tables::raw_get(&tx, schema::META, LEGACY_CLEARED)?.is_none()
        };
        if ledger_due {
            let _guard = self.lock_writer()?;
            let (removed, more) = self
                .ledger_write_locked(sample, true, |tx, now| {
                    let (counters, more_counters) = work_floor::sweep(
                        tx,
                        schema::SIGNUP_COUNTS,
                        &work_floor::signup_tags(now),
                        SWEEP_ROWS,
                    )?;
                    let (orphans, more_orphans) = self.reclaim_unactivated_tx(tx, now)?;
                    let (legacy, more_legacy) =
                        if tables::raw_get(tx, schema::META, LEGACY_CLEARED)?.is_none() {
                            clear_legacy(
                                tx,
                                schema::SIGNUP_COUNTS,
                                &LEGACY_LEDGER_KEYS,
                                schema::META,
                                SWEEP_ROWS,
                            )?
                        } else {
                            (0, false)
                        };
                    Ok((
                        counters + orphans + legacy,
                        more_counters || more_orphans || more_legacy,
                    ))
                })?
                .into_outcome();
            outcome.processed += removed;
            outcome.more_due_work |= more;
        }
        Ok(outcome)
    }

    /// Reclaims due enrollments in the ledger transaction `tx`; the caller
    /// holds the writer lock. Returns the rows visited and whether more are due.
    fn reclaim_unactivated_tx(&self, tx: &WriteTransaction, now: u64) -> Result<(usize, bool)> {
        let cutoff = enrollment_cutoff(now);
        let rows = tables::scan_prefix(
            tx,
            schema::SIGNUP_COUNTS,
            &[ENROLLED_DAY],
            None,
            SWEEP_ROWS + 1,
            64 * 1024,
        )?;
        let mut visited = 0;
        for (key, _) in rows {
            if work_floor::key_bucket(&key)? > cutoff {
                return Ok((visited, false));
            }
            if visited == SWEEP_ROWS {
                return Ok((visited, true));
            }
            let allocation = AllocationId::from_bytes(
                key.get(9..)
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or(StoreError::Integrity)?,
            );
            self.reclaim_if_unactivated(tx, allocation)?;
            tables::delete(tx, schema::SIGNUP_COUNTS, &key)?;
            visited += 1;
        }
        Ok((visited, false))
    }

    fn reclaim_if_unactivated(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
    ) -> Result<()> {
        let binding = match tables::get::<AdmissionLedger>(
            tx,
            schema::ADMISSION_LEDGER,
            allocation.as_bytes(),
        ) {
            Ok(Some(binding)) => binding,
            Ok(None) => return Ok(()),
            // A row from a newer build is never guessed at.
            Err(error) if tables::unknown(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        let activated = binding.roster_revision != 0
            || self.read(|message| {
                Ok(tables::raw_get(message, schema::ALLOCATIONS, allocation.as_bytes())?.is_some())
            })?;
        if activated {
            return Ok(());
        }
        let certificate = match tables::get::<AllocationCertificate>(
            tx,
            schema::CERTIFICATES,
            allocation.as_bytes(),
        ) {
            Ok(certificate) => certificate,
            Err(error) if tables::unknown(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        if let Some(account) = certificate.and_then(|certificate| certificate.ext.account)
            && tables::get::<AdmissionLedger>(tx, schema::ACCOUNT_ALLOCATIONS, account.as_bytes())?
                .is_some_and(|bound| bound.allocation == allocation)
        {
            tables::delete(tx, schema::ACCOUNT_ALLOCATIONS, account.as_bytes())?;
        }
        tables::delete(tx, schema::CERTIFICATES, allocation.as_bytes())?;
        tables::delete(tx, schema::ADMISSION_LEDGER, allocation.as_bytes())
    }

    /// Re-admits an allocation whose certificate this service signed but
    /// whose admission was reclaimed for never activating, so its first
    /// activation works without a new signup. Only an allocation the message
    /// store has never installed qualifies: with installed control present a
    /// missing ledger stays `LedgerMissing`, as its replay floor is lost.
    /// The caller holds the writer lock and has verified `roster`, including
    /// the certificate's service signature.
    pub(crate) fn readmit_locked(
        &self,
        roster: &RootSlotRoster,
        sample: ClockSample,
    ) -> Result<()> {
        let certificate = roster.certificate.decode()?;
        if certificate.store_id != self.config.store_id
            || certificate.allocation != roster.allocation
            || self.read(|message| {
                Ok(
                    tables::raw_get(message, schema::ALLOCATIONS, roster.allocation.as_bytes())?
                        .is_some(),
                )
            })?
        {
            return Err(StoreError::LedgerMissing);
        }
        if counters::global(&self.db.begin_read()?)?.control_bytes >= self.config.control_bytes {
            return Err(StoreError::Full);
        }
        self.ledger_write_locked(sample, true, |tx, now| {
            if let Some(account) = certificate.ext.account {
                match tables::get::<AdmissionLedger>(
                    tx,
                    schema::ACCOUNT_ALLOCATIONS,
                    account.as_bytes(),
                )? {
                    Some(bound) if bound.allocation != roster.allocation => {
                        return Err(StoreError::AccountNotAllowed);
                    }
                    _ => {}
                }
            }
            let binding = AdmissionLedger {
                store_id: self.config.store_id,
                allocation: roster.allocation,
                recovery_key: certificate.recovery_key,
                recovery_encryption_key: certificate.recovery_encryption_key,
                roster_revision: 0,
                roster_hash: [0; 32],
                ext: Default::default(),
            };
            tables::put(
                tx,
                schema::CERTIFICATES,
                roster.allocation.as_bytes(),
                &certificate,
            )?;
            tables::put(
                tx,
                schema::ADMISSION_LEDGER,
                roster.allocation.as_bytes(),
                &binding,
            )?;
            if let Some(account) = certificate.ext.account {
                tables::put(
                    tx,
                    schema::ACCOUNT_ALLOCATIONS,
                    account.as_bytes(),
                    &binding,
                )?;
            }
            // Should this activation fail, the allocation is reclaimed again.
            let day = now / work_floor::DAY_MS;
            tables::put(
                tx,
                schema::SIGNUP_COUNTS,
                &work_floor::counter_key(ENROLLED_DAY, day, &[roster.allocation.as_bytes()]),
                &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                    bucket: day,
                    count: 1,
                    ext: Default::default(),
                },
            )
        })?
        .into_outcome();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
