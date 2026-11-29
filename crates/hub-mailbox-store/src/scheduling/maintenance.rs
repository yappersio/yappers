//! Service-owned scan hints advance one bounded operation between foreground jobs.

use crate::{ClockSample, Result, Store, StoreError, schema, tables};
use hub_core::mailbox::{grants::MAX_GRANT_DECISIONS, ids::AllocationId};
use std::collections::VecDeque;

const MAX_HINTS: usize = 32;
/// A busy hint set never owns the scheduler for longer than this many turns:
/// one turn is then the allocation scan, so a single namespace that keeps
/// refilling its hint cannot starve every other allocation's maintenance.
const MAX_CONSECUTIVE_HINTS: usize = 3;
// One stable maximum-sized grant set can always finish within this many turns.
// Repeated generation changes cannot retain the single hash job indefinitely.
const MAX_DIGEST_TURNS: usize = MAX_GRANT_DECISIONS.div_ceil(crate::grants::digest::ROWS_PER_TURN);

/// Bounded, disposable maintenance scheduling state. A restart resumes through
/// durable per-operation cursors; losing these scan hints never loses custody.
#[derive(Default)]
pub struct MaintenanceCursor {
    phase: u8,
    allocation_after: Option<Vec<u8>>,
    active: Option<AllocationId>,
    hints: VecDeque<AllocationId>,
    hint_streak: usize,
    digest_turns: usize,
    expiry_due: bool,
    records_due: bool,
    slots_due: bool,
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
        self.expiry_due || self.records_due || self.active.is_some() || !self.hints.is_empty()
    }

    fn choose(&mut self, store: &Store) -> Result<Option<AllocationId>> {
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
        let Some((key, _)) = rows.into_iter().next() else {
            // The scan wrapped; a waiting hint takes this turn instead.
            self.allocation_after = None;
            return Ok(self.hints.pop_front());
        };
        // Advance before decoding: one malformed key cannot pin this scan forever.
        self.allocation_after = Some(key.clone());
        Ok(Some(AllocationId::from_bytes(
            key.as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        )))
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
        let processed = match phase {
            0 => {
                let work = self.sweep_expired_work(sample)?.into_outcome();
                // Stale cost counters and never-activated enrollments ride
                // the expiry phase; nothing is written while nothing is due.
                let limits = self.limits_turn(sample)?;
                cursor.expiry_due = work.more_due_work || limits.more_due_work;
                expired_items = work.expired_items;
                work.processed + limits.processed
            }
            1 => {
                let work = self.cleanup_record_work(sample)?.into_outcome();
                cursor.records_due = work.more_due_work;
                work.processed
            }
            2 => {
                cursor.digest_turns = 0;
                cursor.slots_due = false;
                cursor.active = cursor.choose(self)?;
                if let Some(allocation) = cursor.active {
                    if self.clock_health(sample)?.admission_frozen {
                        return Err(StoreError::Clock);
                    }
                    let processed = self.maintain_slots(sample, allocation)?.into_outcome();
                    // Revisit a productive allocation after its digest turn. A final
                    // empty visit clears this conservative continuation hint.
                    cursor.slots_due = processed > 0;
                    processed
                } else {
                    0
                }
            }
            3 => {
                if let Some(allocation) = cursor.active.take() {
                    match self.maintain_grant_digest(sample, allocation) {
                        Ok(false) => {
                            cursor.digest_turns = cursor.digest_turns.saturating_add(1);
                            if cursor.digest_turns >= MAX_DIGEST_TURNS {
                                self.abandon_grant_digest(allocation)?;
                                cursor.digest_turns = 0;
                                if !cursor.hint(allocation) {
                                    return Err(StoreError::Integrity);
                                }
                            } else {
                                cursor.active = Some(allocation);
                                cursor.phase = 3;
                            }
                        }
                        result => {
                            cursor.digest_turns = 0;
                            result?;
                            if cursor.slots_due && !cursor.hint(allocation) {
                                return Err(StoreError::Integrity);
                            }
                        }
                    }
                    1
                } else {
                    0
                }
            }
            _ => return Err(StoreError::Integrity),
        };
        Ok(MaintenanceOutcome {
            processed,
            expired_items,
            more_due_work: cursor.has_pending(),
        })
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
}

#[cfg(test)]
mod tests;
