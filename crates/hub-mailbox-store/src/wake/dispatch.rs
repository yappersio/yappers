//! Durable wake claims and bounded provider-result application; no network work occurs here.
use super::*;
use hub_core::{
    codec::decode_canonical_body,
    push::{PushWake, PushWakeClass, PushWakeResult, SealedPushRegistration},
};

// R5 transient retry floor; bounded by each original dirty-transition deadline.
const MIN_RETRY_DELAY_MS: u64 = 1_000;
/// MBX-08: the longest wait between two tries of one wake. A `RETRY` (a token inside its
/// gateway spacing, a provider hiccup) waits twice as long each time from
/// [`MIN_RETRY_DELAY_MS`], so one wake is offered about seven times before its deadline rather
/// than every second.
/// bound: object -- delay of one retry, ending at the wake deadline.
const MAX_RETRY_DELAY_MS: u64 = 32_000;

/// The wait before the next try of a wake that answered `RETRY` on its `attempts`-th try.
fn retry_delay(attempts: u8, retry_after_ms: u32) -> u64 {
    let doublings = attempts.saturating_sub(1).min(16);
    MIN_RETRY_DELAY_MS
        .saturating_mul(1_u64 << doublings)
        .min(MAX_RETRY_DELAY_MS)
        .max(u64::from(retry_after_ms))
}

/// One claimed R5 wake; provider I/O happens only after its transaction commits.
pub struct WakeDispatch {
    key: Vec<u8>,
    registration: Vec<u8>,
    row: WakeRow,
    wake: PushWake,
}
impl WakeDispatch {
    /// Existing provider envelope, carrying no message body or account identity.
    pub const fn wake(&self) -> &PushWake {
        &self.wake
    }
    /// Immutable dirty-transition retry deadline.
    pub const fn deadline(&self) -> u64 {
        self.row.deadline
    }
}
impl Store {
    /// Claims at most 64 ready wakes, fairly scanning at most 128 persisted rows.
    pub fn take_wakes(&self, sample: ClockSample) -> Result<StoreCommit<Vec<WakeDispatch>>> {
        self.write(sample, false, |tx, now| {
            let after = tables::raw_get(tx, schema::MAINTENANCE, b"wake-scan")?;
            let rows = tables::scan_prefix(
                tx,
                schema::PENDING_WAKES,
                &[],
                after.as_deref(),
                128,
                data::TURN_BYTES,
            )?;
            let mut wakes = Vec::new();
            let mut last = None;
            for (key, bytes) in rows {
                if wakes.len() == hub_core::push::MAX_PUSH_WAKES_PER_BATCH {
                    break;
                }
                last = Some(key.clone());
                let row: WakeRow = match decode_canonical_body(&bytes) {
                    Ok(row) => row,
                    Err(hub_core::codec::CanonicalWireError::Unknown(_)) => continue,
                    // SRV-09: a wake is disposable (its message stays in the
                    // inbox), so a row that does not decode is dropped rather
                    // than failing every batch on the store.
                    Err(_) => {
                        tables::delete(tx, schema::PENDING_WAKES, &key)?;
                        continue;
                    }
                };
                // One row's failed lookup skips that row only; its deadline
                // still removes it. Only a storage failure stops the batch.
                match self.claim_wake_tx(tx, now, key, row) {
                    Ok(Some(wake)) => wakes.push(wake),
                    Ok(None) => {}
                    Err(error) if error.is_storage_failure() => return Err(error),
                    Err(_) => {}
                }
            }
            if let Some(last) = last {
                tables::raw_put(tx, schema::MAINTENANCE, b"wake-scan", &last)?;
            } else {
                tables::remove(tx, schema::MAINTENANCE, b"wake-scan")?;
            }
            Ok(wakes)
        })
    }
    /// Claims one decoded wake row, or None when it is not ready, not
    /// deliverable now, or removed. Every fallible read precedes its writes.
    fn claim_wake_tx(
        &self,
        tx: &WriteTransaction,
        now: u64,
        key: Vec<u8>,
        mut row: WakeRow,
    ) -> Result<Option<WakeDispatch>> {
        if now >= row.deadline {
            tables::remove(tx, schema::PENDING_WAKES, &key)?;
            return Ok(None);
        }
        if now < row.next_attempt {
            return Ok(None);
        }
        match self.current_publisher_slot(tx, row.allocation, row.slot) {
            Ok(_) => {}
            Err(StoreError::Auth | StoreError::Rebuild) => return Ok(None),
            Err(error) if tables::unknown(&error) => return Ok(None),
            Err(error) => return Err(error),
        }
        let Some(slot): Option<SlotRecord> = tables::get(
            tx,
            schema::SLOTS,
            &schema::slot_key(row.allocation, row.slot),
        )?
        else {
            return Ok(None);
        };
        let Some(registration) = slot.push_registration else {
            tables::remove(tx, schema::PENDING_WAKES, &key)?;
            return Ok(None);
        };
        if slot.state == SlotState::DORMANT {
            tables::remove(tx, schema::PENDING_WAKES, &key)?;
            return Ok(None);
        }
        let value: SealedPushRegistration = match decode_canonical_body(registration.as_slice()) {
            Ok(value) => value,
            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        row.attempts = row.attempts.checked_add(1).ok_or(StoreError::Integrity)?;
        row.next_attempt = now
            .checked_add(crate::policy::WAKE_LEASE_MS)
            .ok_or(StoreError::Clock)?
            .min(row.deadline);
        tables::put(tx, schema::PENDING_WAKES, &key, &row)?;
        let class = if row.wake == Wake::CALL {
            PushWakeClass::CALL
        } else {
            PushWakeClass::MESSAGE
        };
        Ok(Some(WakeDispatch {
            key,
            registration: registration.as_slice().to_vec(),
            row,
            wake: PushWake {
                class,
                registration: value,
            },
        }))
    }

    /// Applies a matching provider outcome without deleting a concurrently refreshed token.
    pub fn complete_wake(
        &self,
        sample: ClockSample,
        claim: &WakeDispatch,
        result: PushWakeResult,
        retry_after_ms: u32,
    ) -> Result<StoreCommit<()>> {
        self.complete_wakes(sample, &[(claim, result)], retry_after_ms)
    }

    /// Applies one gateway batch in one Immediate transaction, retaining each
    /// claim's dirty-generation/token checks. Accepts one through 64 outcomes;
    /// unknown provider outcomes leave their wake pending and do not affect siblings.
    pub fn complete_wakes(
        &self,
        sample: ClockSample,
        outcomes: &[(&WakeDispatch, PushWakeResult)],
        retry_after_ms: u32,
    ) -> Result<StoreCommit<()>> {
        if outcomes.is_empty() || outcomes.len() > hub_core::push::MAX_PUSH_WAKES_PER_BATCH {
            return Err(StoreError::Malformed);
        }
        self.write(sample, false, |tx, now| {
            for (claim, result) in outcomes {
                complete_wake_tx(tx, now, claim, *result, retry_after_ms)?;
            }
            Ok(())
        })
    }
}

fn complete_wake_tx(
    tx: &WriteTransaction,
    now: u64,
    claim: &WakeDispatch,
    result: PushWakeResult,
    retry_after_ms: u32,
) -> Result<()> {
    if !matches!(
        result,
        PushWakeResult::SENT
            | PushWakeResult::GONE
            | PushWakeResult::RATE_LIMITED
            | PushWakeResult::RETRY
            | PushWakeResult::REJECTED
    ) {
        return Ok(());
    }
    let mut row = match tables::get::<WakeRow>(tx, schema::PENDING_WAKES, &claim.key) {
        Ok(Some(row)) => row,
        Ok(None) => return Ok(()),
        Err(error) if tables::unknown(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    if row.dirty_since != claim.row.dirty_since || row.attempts != claim.row.attempts {
        return Ok(());
    }
    // Push review: a provider rate limit (429) is the provider asking for a later try, not a
    // verdict on the wake; it is retried within the deadline like RETRY instead of dropped.
    let retry = result == PushWakeResult::RETRY || result == PushWakeResult::RATE_LIMITED;
    if row.dirty_generation != claim.row.dirty_generation && now < row.deadline {
        let coalesce = if row.wake == Wake::MESSAGE {
            crate::policy::MESSAGE_WAKE_DELAY_MS
        } else {
            0
        };
        let delay = if retry {
            retry_delay(row.attempts, retry_after_ms).max(coalesce)
        } else {
            coalesce
        };
        row.next_attempt = now
            .checked_add(delay)
            .ok_or(StoreError::Clock)?
            .min(row.deadline);
        tables::put(tx, schema::PENDING_WAKES, &claim.key, &row)?;
        return Ok(());
    }
    if retry && now < row.deadline {
        row.next_attempt = now
            .checked_add(retry_delay(row.attempts, retry_after_ms))
            .ok_or(StoreError::Clock)?
            .min(row.deadline);
        tables::put(tx, schema::PENDING_WAKES, &claim.key, &row)?;
        return Ok(());
    }
    if result == PushWakeResult::GONE {
        let key = schema::slot_key(row.allocation, row.slot);
        if let Some(mut slot) = tables::get::<SlotRecord>(tx, schema::SLOTS, &key)?
            && slot
                .push_registration
                .as_ref()
                .is_some_and(|value| value.as_slice() == claim.registration)
        {
            slot.push_registration = None;
            tables::put(tx, schema::SLOTS, &key, &slot)?;
            clear_slot_tx(tx, row.allocation, row.slot)?;
        }
    }
    tables::remove(tx, schema::PENDING_WAKES, &claim.key)?;
    Ok(())
}
