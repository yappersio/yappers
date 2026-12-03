//! Service-owned scan hints advance one bounded operation between foreground jobs.

use crate::{ClockSample, Result, Store, StoreError, schema, tables};
use hub_core::mailbox::ids::AllocationId;
use std::collections::VecDeque;

/// bound: object -- one scheduling turn; digests are per allocation and round-robin (SRV-10).
const MAX_HINTS: usize = 32;
/// A busy hint set never owns the scheduler for longer than this many turns:
/// one turn is then the allocation scan, so a single namespace that keeps
/// refilling its hint cannot starve every other allocation's maintenance.
///
/// bound: object -- one scheduling turn; digests are per allocation and round-robin (SRV-10).
const MAX_CONSECUTIVE_HINTS: usize = 3;

/// Bounded, disposable maintenance scheduling state. A restart resumes through
/// durable per-operation cursors; losing these scan hints never loses custody.
#[derive(Default)]
pub struct MaintenanceCursor {
    phase: u8,
    allocation_after: Option<Vec<u8>>,
    active: Option<AllocationId>,
    hints: VecDeque<AllocationId>,
    hint_streak: usize,
    /// Established allocations counted so far in this full scan pass, and
    /// whether the pass started at the beginning (`fair::census`).
    census: u64,
    census_from_start: bool,
    /// Round-robin position over unfinished digest jobs (SRV-10).
    digest_after: Option<AllocationId>,
    digests_due: bool,
    reclaim_due: bool,
    expiry_due: bool,
    records_due: bool,
    slots_due: bool,
    /// Consecutive quarantining turns of the expiry and the record task; at
    /// `MAX_QUARANTINE_STREAK` the task stops until the next restart.
    quarantine_streak: [usize; 2],
}

impl MaintenanceCursor {
    /// Counts one turn of `task`; true once its quarantine streak just
    /// reached the stopping point.
    fn note_quarantine(&mut self, task: usize, quarantined: usize) -> bool {
        if self.stopped(task) {
            return false;
        }
        let Some(streak) = self.quarantine_streak.get_mut(task) else {
            return false;
        };
        *streak = if quarantined > 0 {
            streak.saturating_add(1)
        } else {
            0
        };
        *streak == crate::quarantine::MAX_QUARANTINE_STREAK
    }

    fn stopped(&self, task: usize) -> bool {
        self.quarantine_streak
            .get(task)
            .is_some_and(|streak| *streak >= crate::quarantine::MAX_QUARANTINE_STREAK)
    }
}

impl MaintenanceCursor {
    /// Prioritizes a known affected namespace without granting it any authority.
    /// False means the bounded queue is full; the background scan still reaches it.
    pub fn hint(&mut self, allocation: AllocationId) -> bool {
        if self.active == Some(allocation) || self.hints.contains(&allocation) {
            return true;
        }
        // An active hash owns one queue position so yielding can always place it
        // behind existing hints without evicting another allocation's work.
        if self.hints.len() + usize::from(self.active.is_some()) >= MAX_HINTS {
            return false;
        }
        self.hints.push_back(allocation);
        true
    }

    /// Concrete queued work may take another bounded turn after yielding to
    /// foreground requests. Otherwise the adapter may wait for its idle deadline.
    pub fn has_pending(&self) -> bool {
        self.expiry_due
            || self.records_due
            || self.digests_due
            || self.reclaim_due
            || self.active.is_some()
            || !self.hints.is_empty()
    }

    fn choose(&mut self, store: &Store, sample: ClockSample) -> Result<Option<AllocationId>> {
        if self.hint_streak < MAX_CONSECUTIVE_HINTS
            && let Some(allocation) = self.hints.pop_front()
        {
            self.hint_streak += 1;
            return Ok(Some(allocation));
        }
        self.hint_streak = 0;
        let rows = store.read(|tx| {
            tables::scan_prefix(
                tx,
                schema::ALLOCATIONS,
                b"",
                self.allocation_after.as_deref(),
                1,
                16 * 1024,
            )
        })?;
        if self.allocation_after.is_none() {
            self.census = 0;
            self.census_from_start = true;
        }
        let Some((key, _)) = rows.into_iter().next() else {
            // The scan wrapped; a finished pass publishes its census, and a
            // waiting hint takes this turn instead.
            self.allocation_after = None;
            if std::mem::take(&mut self.census_from_start) && store.config.is_public() {
                let established = self.census;
                store
                    .write(sample, false, |tx, _| {
                        crate::fair::publish_census(tx, established)
                    })?
                    .into_outcome();
            }
            return Ok(self.hints.pop_front());
        };
        // Advance before decoding: one malformed key cannot pin this scan forever.
        self.allocation_after = Some(key.clone());
        let allocation = AllocationId::from_bytes(
            key.as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        if store.config.is_public() {
            let today = store.service_day(sample);
            if store.read(|tx| {
                Ok(crate::standing::load(tx, allocation)?
                    .is_some_and(|standing| standing.established(today)))
            })? {
                self.census = self.census.saturating_add(1);
            }
        }
        Ok(Some(allocation))
    }
}

impl Store {
    /// Performs one bounded maintenance domain, preserving all time and deletion fences.
    /// Continuation includes understood due work in any domain, so an empty phase
    /// cannot throttle another domain's backlog. A failed turn is never a hot retry.
    pub fn maintenance_turn(
        &self,
        sample: ClockSample,
        cursor: &mut MaintenanceCursor,
    ) -> Result<MaintenanceOutcome> {
        let phase = cursor.phase;
        cursor.phase = (phase + 1) % 4;
        let mut expired_items = 0;
        let mut quarantined = 0;
        let mut quarantine_stopped = false;
        let processed = match phase {
            0 => {
                let work = if cursor.stopped(0) {
                    MaintenanceOutcome::default()
                } else {
                    self.sweep_expired_work(sample)?
                };
                quarantined = work.quarantined;
                quarantine_stopped = cursor.note_quarantine(0, quarantined);
                // Stale cost counters and never-activated enrollments ride
                // the expiry phase; nothing is written while nothing is due.
                let limits = self.limits_turn(sample)?;
                cursor.expiry_due = work.more_due_work || limits.more_due_work;
                expired_items = work.expired_items;
                work.processed + limits.processed
            }
            1 => {
                let work = if cursor.stopped(1) {
                    MaintenanceOutcome::default()
                } else {
                    self.cleanup_record_work(sample)?
                };
                quarantined = work.quarantined;
                quarantine_stopped = cursor.note_quarantine(1, quarantined);
                cursor.records_due = work.more_due_work;
                // Idle reclaim rides the record phase: one bounded turn.
                let reclaimed = self.reclaim_turn(sample)?;
                cursor.reclaim_due = self.reclaim_pending()?;
                work.processed + reclaimed
            }
            2 => {
                cursor.slots_due = false;
                cursor.active = cursor.choose(self, sample)?;
                if let Some(allocation) = cursor.active {
                    if self.clock_health(sample)?.admission_frozen {
                        return Err(StoreError::Clock);
                    }
                    if self.reclaiming(allocation)? {
                        cursor.active = None;
                        return Ok(MaintenanceOutcome {
                            processed: 0,
                            expired_items: 0,
                            more_due_work: cursor.has_pending(),
                            quarantined: 0,
                            quarantine_stopped: false,
                        });
                    }
                    let processed = self.maintain_slots(sample, allocation)?.into_outcome();
                    // Revisit a productive allocation after its digest turn. A final
                    // empty visit clears this conservative continuation hint.
                    cursor.slots_due = processed > 0;
                    // An idle allocation with no friends starts its reclaim.
                    if processed == 0 && self.consider_reclaim(sample, allocation)? {
                        cursor.reclaim_due = true;
                    }
                    processed
                } else {
                    0
                }
            }
            3 => {
                // SRV-10: one step for the allocation just visited (starting
                // its job when its digest is dirty), then one step for the
                // next unfinished job round-robin. No allocation holds the
                // digest work for longer than its own step.
                let mut steps = 0;
                let stepped = cursor.active.take();
                if let Some(allocation) = stepped {
                    self.digest_step(sample, allocation)?;
                    steps += 1;
                    if cursor.slots_due && !cursor.hint(allocation) {
                        return Err(StoreError::Integrity);
                    }
                }
                let mut next = self.next_grant_digest(cursor.digest_after)?;
                if next.is_some() && next == stepped {
                    next = self
                        .next_grant_digest(next)?
                        .filter(|other| next != Some(*other));
                }
                if let Some(next) = next {
                    cursor.digest_after = Some(next);
                    self.digest_step(sample, next)?;
                    steps += 1;
                }
                cursor.digests_due = self.grant_digests_pending()?;
                steps
            }
            _ => return Err(StoreError::Integrity),
        };
        Ok(MaintenanceOutcome {
            processed,
            expired_items,
            more_due_work: cursor.has_pending(),
            quarantined,
            quarantine_stopped,
        })
    }
}

impl Store {
    /// One digest step whose failure stays with its allocation: busy is
    /// retried later, and a corrupt grant set keeps only that allocation's
    /// digest dirty. Only a store-wide failure ends the turn.
    fn digest_step(&self, sample: ClockSample, allocation: AllocationId) -> Result<()> {
        match self.maintain_grant_digest(sample, allocation) {
            Ok(_) | Err(StoreError::RetryLater) => Ok(()),
            Err(error) if crate::quarantine::row_fault(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Result of one finite maintenance turn, independent of its rescheduling delay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaintenanceOutcome {
    /// Entries/pages reclaimed, slot rows visited, or one digest step performed.
    pub processed: usize,
    /// Resident copies removed by expired validity intervals in this turn.
    pub expired_items: usize,
    /// Another bounded turn can advance pending work without an idle wait.
    pub more_due_work: bool,
    /// Rows this turn moved aside because they could not be processed.
    pub quarantined: usize,
    /// This turn stopped a task after too many consecutive quarantines; the
    /// host must report it (the task stays stopped until a restart).
    pub quarantine_stopped: bool,
}

#[cfg(test)]
mod tests;
