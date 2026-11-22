//! Cleanup instead of caps (owner decision 2026-11-22): bounded maintenance
//! reclaims the cost counters of past buckets (`work_floor.rs`), the
//! first-seen rows of senders unseen for 30 days, and every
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
    ClockSample, MaintenanceOutcome, Result, Store, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId,
    provisioning::AllocationCertificate,
    storage_types::{control_rows::ControlCounter, ledger::AdmissionLedger},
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

const AGE_CURSOR: &[u8] = b"sender-age-cursor";
const AGE_PASS_DAY: &[u8] = b"sender-age-day";

/// Whether a pass over sender first-seen rows is under way or due today.
fn sender_ages_due(tx: &impl ReadTables, now: u64) -> Result<bool> {
    if tables::raw_get(tx, schema::MAINTENANCE, AGE_CURSOR)?.is_some() {
        return Ok(true);
    }
    Ok(
        match tables::raw_get(tx, schema::MAINTENANCE, AGE_PASS_DAY)? {
            Some(day) => tables::u64_value(&day)? < now / work_floor::DAY_MS,
            None => true,
        },
    )
}

/// One page of the daily pass dropping senders unseen for
/// `SENDER_AGE_RETENTION_DAYS`; storage stays bounded by recent senders.
fn sweep_sender_ages(tx: &WriteTransaction, now: u64) -> Result<(usize, bool)> {
    let today = now / work_floor::DAY_MS;
    let after = tables::raw_get(tx, schema::MAINTENANCE, AGE_CURSOR)?;
    let rows = tables::scan_prefix(
        tx,
        schema::RATES,
        &[work_floor::SENDER_AGE],
        after.as_deref(),
        SWEEP_ROWS,
        64 * 1024,
    )?;
    let mut removed = 0;
    for (key, value) in &rows {
        let row: ControlCounter = hub_core::codec::decode_canonical_body(value)?;
        if u64::from(row.count).saturating_add(work_floor::SENDER_AGE_RETENTION_DAYS) < today {
            tables::delete(tx, schema::RATES, key)?;
            removed += 1;
        }
    }
    match rows.last() {
        Some((key, _)) if rows.len() == SWEEP_ROWS => {
            tables::raw_put(tx, schema::MAINTENANCE, AGE_CURSOR, key)?;
            Ok((removed, true))
        }
        _ => {
            tables::delete(tx, schema::MAINTENANCE, AGE_CURSOR)?;
            tables::raw_put(tx, schema::MAINTENANCE, AGE_PASS_DAY, &today.to_be_bytes())?;
            Ok((removed, false))
        }
    }
}

/// The enrollment day at or before which an unactivated allocation is due.
fn enrollment_cutoff(now: u64) -> u64 {
    (now / work_floor::DAY_MS).saturating_sub(UNACTIVATED_RETENTION_DAYS)
}

impl Store {
    /// One bounded cleanup turn. Nothing is written while nothing is due.
    pub(crate) fn limits_turn(&self, sample: ClockSample) -> Result<MaintenanceOutcome> {
        let now = self.time(sample, true)?;
        let mut outcome = MaintenanceOutcome::default();
        let message_due = self.read(|tx| {
            Ok(stale(tx, schema::RATES, &work_floor::request_tags(now))?
                || sender_ages_due(tx, now)?)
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
                    let (ages, more_ages) = if sender_ages_due(tx, now)? {
                        sweep_sender_ages(tx, now)?
                    } else {
                        (0, false)
                    };
                    Ok((counters + ages, more_counters || more_ages))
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
                    Ok((counters + orphans, more_counters || more_orphans))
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
}

#[cfg(test)]
mod tests;
