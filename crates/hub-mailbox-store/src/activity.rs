//! Read transactions upgrade only for due authenticated slot activity.
//!
//! The initial read validates the operation before any durable touch. An upgrade
//! rechecks current authority under the writer mutex, commits one bounded turn,
//! then repeats the read against a fresh snapshot. Same-day active readers never
//! acquire the writer mutex or persist a clock floor.

use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreError, dormancy, tables::ReadTables,
};

impl Store {
    pub(crate) fn read_with_activity<T>(
        &self,
        sample: ClockSample,
        actor: Option<&Actor>,
        context: &RequestContext,
        read: impl Fn(&redb::ReadTransaction, u64) -> Result<T>,
    ) -> Result<T> {
        let now = self.time(sample, false)?;
        let (value, due) = self.read(|tx| {
            let value = read(tx, now)?;
            let due = if let Some(actor) = actor {
                self.reader_activity_due(tx, actor, context, now)?
            } else {
                false
            };
            Ok((value, due))
        })?;
        if !due {
            return Ok(value);
        }
        if let Some(actor) = actor {
            let guard = self.lock_writer()?;
            // Another reader may have refreshed the day while this one waited.
            let due = self.read(|tx| self.reader_activity_due(tx, actor, context, now))?;
            if due {
                self.write_locked(sample, false, |tx, now| {
                    self.reader_activity_due(tx, actor, context, now)?;
                    let slot = actor.slot().ok_or(StoreError::Auth)?;
                    dormancy::touch_slot_tx(tx, actor.allocation(), slot, now)?;
                    dormancy::backfill_slot_tx(tx, actor.allocation(), slot, now)?;
                    Ok(())
                })?
                .into_outcome();
            }
            drop(guard);
        }
        self.read(|tx| read(tx, self.time(sample, false)?))
    }

    fn reader_activity_due(
        &self,
        tx: &impl ReadTables,
        actor: &Actor,
        context: &RequestContext,
        now: u64,
    ) -> Result<bool> {
        self.check_actor(actor, context)?;
        let slot = actor.slot().ok_or(StoreError::Auth)?;
        let control = self.current_allocation(tx, actor.allocation())?;
        let row = self.slot_binding(tx, &control.roster.decode()?, slot)?;
        self.require_activated(tx, actor.allocation(), slot, &row)?;
        // Auth reports REBUILDING for a current roster; it may still refresh an
        // already installed slot while other positions await maintenance.
        dormancy::activity_due(tx, actor.allocation(), slot, now)
    }
}

#[cfg(test)]
mod tests;
