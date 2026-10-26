//! Service-owned scan hints advance one bounded operation between foreground jobs.

use crate::{ClockSample, Result, Store, StoreError, schema, tables};
use hub_core::mailbox_next::{grants::MAX_GRANT_DECISIONS, ids::AllocationId};
use std::collections::VecDeque;

const MAX_HINTS: usize = 32;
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
    digest_turns: usize,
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
        self.active.is_some() || !self.hints.is_empty()
    }

    fn choose(&mut self, store: &Store) -> Result<Option<AllocationId>> {
        if let Some(allocation) = self.hints.pop_front() {
            return Ok(Some(allocation));
        }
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
            self.allocation_after = None;
            return Ok(None);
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
    /// Performs exactly one bounded expiry, record, slot or grant-digest turn.
    /// The adapter calls this between foreground jobs, never across network I/O.
    /// Time-dependent maintenance pauses during a clock freeze; exact digest
    /// rebuilding remains available. Errors advance the outer scan so one bad
    /// namespace does not prevent work for other allocations. Returns whether
    /// this turn performed bounded work; false requests an adapter idle backoff.
    pub fn maintenance_turn(
        &self,
        sample: ClockSample,
        cursor: &mut MaintenanceCursor,
    ) -> Result<bool> {
        let phase = cursor.phase;
        cursor.phase = (phase + 1) % 4;
        match phase {
            0 => return Ok(self.sweep_expired(sample)?.into_outcome() > 0),
            1 => return Ok(self.cleanup_records(sample)?.into_outcome() > 0),
            2 => {
                cursor.digest_turns = 0;
                cursor.active = cursor.choose(self)?;
                if let Some(allocation) = cursor.active {
                    if self.clock_health(sample)?.admission_frozen {
                        return Err(StoreError::Clock);
                    }
                    return Ok(self.maintain_slots(sample, allocation)?.into_outcome() > 0);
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
                        }
                    }
                    return Ok(true);
                }
            }
            _ => return Err(StoreError::Integrity),
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
