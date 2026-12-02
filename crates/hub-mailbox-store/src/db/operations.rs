//! Explicit operator recovery of a stale image or a known incorrect clock anchor.

use super::*;
use crate::clock::ClockHealth;
use hub_core::mailbox::storage_types::control_rows::{ClockCorrection, RestoreMarker};

const RESTORED: &[u8] = b"restored";
const CLOCK_CORRECTION: &[u8] = b"clock_correction";

impl Store {
    /// Opens an explicitly restored existing image with a new random incarnation.
    ///
    /// Both files must already exist and have the current format. The caller must
    /// stop the service before restoring files and retain the newest admission
    /// ledger. This rotates the message identity durably without lowering any
    /// roster floor; stale control remains fenced until its exact current replay.
    pub fn open_restored(
        message_path: impl AsRef<Path>,
        ledger_path: impl AsRef<Path>,
        config: StoreConfig,
        sample: ClockSample,
        fresh_incarnation: [u8; 16],
    ) -> Result<Self> {
        for path in [message_path.as_ref(), ledger_path.as_ref()] {
            if std::fs::metadata(path)?.len() == 0 {
                return Err(StoreError::Format);
            }
        }
        let mut store = Self::open(message_path, ledger_path, config, sample, fresh_incarnation)?;
        if store.incarnation.0 == fresh_incarnation {
            return Err(StoreError::Malformed);
        }
        store
            .write(sample, false, |tx, now| {
                let previous: Option<RestoreMarker> = tables::get(tx, schema::META, RESTORED)?;
                let marker = RestoreMarker {
                    old_incarnation: store.incarnation.0,
                    new_incarnation: fresh_incarnation,
                    restored_at_ms: now,
                    ext: previous.map_or_else(Default::default, |marker| marker.ext),
                };
                tables::put(tx, schema::META, RESTORED, &marker)?;
                tables::raw_put(tx, schema::META, IMAGE, &fresh_incarnation)
            })?
            .into_outcome();
        store.incarnation = Incarnation(fresh_incarnation);
        Ok(store)
    }

    /// Returns the frozen state without writing; the service logs state transitions.
    pub fn clock_health(&self, sample: ClockSample) -> Result<ClockHealth> {
        let mut clock = self.clock.lock().map_err(|_| StoreError::Poisoned)?;
        clock.track(sample);
        Ok(clock.health(sample))
    }

    /// SRV-05: once a frozen clock has ticked steadily for
    /// [`crate::clock::CLOCK_SETTLE_MS`] at a plausible wall time, the store
    /// takes it as the operator would: the floor and the anchor move to it,
    /// exactly like [`Self::acknowledge_clock_correction`]. A bogus floor
    /// persisted by a far-future boot, or a wall clock stepped by NTP while
    /// running, then no longer freezes admission until an operator acts.
    /// None while nothing is due.
    pub fn settle_clock(&self, sample: ClockSample) -> Result<Option<ClockHealth>> {
        let _writer = self.lock_writer()?;
        let mut clock = self.clock.lock().map_err(|_| StoreError::Poisoned)?;
        clock.track(sample);
        if !clock.settled(sample) {
            return Ok(None);
        }
        self.correct_clock_locked(&mut clock, sample).map(Some)
    }

    /// Acknowledges an independently verified operator clock correction.
    ///
    /// This privileged local operation deliberately permits time to move behind a
    /// bogus persisted floor. It leaves every item deadline and replay fence
    /// unchanged. Both corrected floors and an audit marker are Immediate before
    /// the runtime anchor changes. An interrupted downward correction retains the
    /// higher floor on reopen until an explicit retry; no remote request invokes this.
    pub fn acknowledge_clock_correction(
        &self,
        sample: ClockSample,
    ) -> Result<StoreCommit<ClockHealth>> {
        let _writer = self.lock_writer()?;
        let mut clock = self.clock.lock().map_err(|_| StoreError::Poisoned)?;
        self.correct_clock_locked(&mut clock, sample)
            .map(|value| StoreCommit { value })
    }

    /// The caller holds the writer and the clock.
    fn correct_clock_locked(
        &self,
        clock: &mut crate::clock::ClockState,
        sample: ClockSample,
    ) -> Result<ClockHealth> {
        let old_floor = clock.health(sample).floor_ms;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeLedger)?;
        corrected_floor(&self.ledger, sample.wall_ms, old_floor)?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::AfterLedger)?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeMessage)?;
        corrected_floor(&self.db, sample.wall_ms, old_floor)?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::AfterMessage)?;
        *clock = ClockState::new(sample, sample.wall_ms);
        // The operator vouches for this wall time: expiry may use it now.
        *self.expiry_base.lock().map_err(|_| StoreError::Poisoned)? =
            (sample.wall_ms, self.uptime(sample));
        Ok(clock.health(sample))
    }
}

fn corrected_floor(db: &Database, floor: u64, old_floor: u64) -> Result<()> {
    let tx = WriteTransaction::new(db.begin_write()?)?;
    let previous: Option<ClockCorrection> = tables::get(&tx, schema::META, CLOCK_CORRECTION)?;
    let marker = ClockCorrection {
        old_floor_ms: old_floor,
        new_floor_ms: floor,
        ext: previous.map_or_else(Default::default, |marker| marker.ext),
    };
    tables::raw_put(&tx, schema::META, FLOOR, &floor.to_be_bytes())?;
    tables::put(&tx, schema::META, CLOCK_CORRECTION, &marker)?;
    tx.commit()
}

#[cfg(test)]
mod tests;
