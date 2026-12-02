//! Bounded adaptive work difficulty; issued offers retain their original difficulty through expiry.

mod attempts;

use super::{policy::WORK_OFFER_LIFETIME_MS, service::Shared, signals::SourceKey};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        replies::WorkChallengeReply,
        requests::WorkChallenge,
        work::{WorkOffer, WorkPurpose},
    },
    wire::Ed25519Signature,
};
use hub_mailbox_store::{RequestContext, StoreError};
use std::{sync::Mutex, time::Duration};

#[derive(Default)]
struct Pressure {
    minute: Option<u64>,
    busy_ms: u64,
    quiet: u8,
    bits: u8,
}

impl Pressure {
    fn advance(&mut self, now: u64) {
        let minute = now / 60_000;
        if let Some(previous) = self.minute {
            if minute <= previous {
                return;
            }
            let elapsed = minute - previous;
            if self.busy_ms > 45_000 {
                self.bits = if self.bits == 0 {
                    8
                } else {
                    self.bits.saturating_add(1).min(20)
                };
                self.quiet = 0;
            } else if self.busy_ms < 30_000 {
                self.quiet = self.quiet.saturating_add(1);
            } else {
                self.quiet = 0;
            }
            let quiet = u64::from(self.quiet).saturating_add(elapsed.saturating_sub(1));
            let reductions = u8::try_from((quiet / 5).min(20)).unwrap_or(20);
            self.bits = self.bits.saturating_sub(reductions);
            self.quiet = u8::try_from(quiet % 5).unwrap_or(0);
        }
        self.minute = Some(minute);
        self.busy_ms = 0;
    }
}

#[derive(Default)]
pub(super) struct WorkPolicy {
    request: Mutex<Pressure>,
    signup: Mutex<Pressure>,
    attempts: Mutex<attempts::Attempts>,
    #[cfg(test)]
    pub(super) evaluations: std::sync::atomic::AtomicUsize,
}

impl WorkPolicy {
    /// MB-19: whether a panic poisoned one of these locks.
    pub(super) fn poisoned(&self) -> bool {
        self.request.is_poisoned() || self.signup.is_poisoned() || self.attempts.is_poisoned()
    }
    fn pressure(&self, purpose: WorkPurpose) -> &Mutex<Pressure> {
        if purpose == WorkPurpose::SIGNUP {
            &self.signup
        } else {
            &self.request
        }
    }
    pub(super) fn bits(&self, purpose: WorkPurpose, now: u64) -> Result<u8, StoreError> {
        let mut pressure = self
            .pressure(purpose)
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        pressure.advance(now);
        Ok(pressure.bits)
    }
    pub(super) fn record(&self, purpose: WorkPurpose, now: u64, busy: Duration) {
        if let Ok(mut pressure) = self.pressure(purpose).lock() {
            pressure.advance(now);
            pressure.busy_ms = pressure
                .busy_ms
                .saturating_add(u64::try_from(busy.as_millis()).unwrap_or(u64::MAX));
        }
    }
}

impl Shared {
    pub(super) fn work_bits(&self, purpose: WorkPurpose, now: u64) -> Result<u8, StoreError> {
        let bits = self.work.bits(purpose, now)?;
        if purpose != WorkPurpose::SIGNUP {
            return Ok(bits);
        }
        // A private mailbox admits only its allowlisted owners: no public
        // signup defences.
        if !self.config.is_public() {
            return Ok(0);
        }
        Ok(if self.store()?.record_pressure()? {
            bits.max(8)
        } else {
            bits
        })
    }
    /// Signs an offer asking the most of: service pressure, the store's
    /// per-sender floor (MS-4) and the in-memory source and spam signals.
    pub(super) fn work_offer(
        &self,
        context: &RequestContext,
        request: &WorkChallenge,
        now: u64,
        source: Option<SourceKey>,
    ) -> Result<WorkChallengeReply, StoreError> {
        let sender = &context.remote_endpoint;
        if !self.signals.take_offer(sender, source, now)? {
            return Err(StoreError::RetryLater);
        }
        let floor = if request.purpose == WorkPurpose::REQUEST {
            let store_floor =
                self.store()?
                    .request_work_floor(request.entry_id, sender, self.sample()?)?;
            self.signals
                .request_floor(store_floor, sender, source, now)?
        } else if self.config.is_public() {
            self.signals.signup_bits(source, now)?
        } else {
            0
        };
        // The store's own signup floor may pass the phone-friendly clamp as
        // the store fills, so the last room costs a Sybil the most.
        let store_floor = if request.purpose == WorkPurpose::SIGNUP && self.config.is_public() {
            self.store()?.signup_work_floor(sender, self.sample()?)?
        } else {
            0
        };
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| StoreError::RetryLater)?;
        let offer = self.config.endpoint_key.sign_work_offer(
            self.store_id,
            self.config.endpoint_key.public_key(),
            WorkOffer {
                purpose: request.purpose,
                entry_id: request.entry_id,
                subject: request.subject,
                body_hash: request.body_hash,
                writer_endpoint: context.remote_endpoint,
                expires_at: now
                    .checked_add(WORK_OFFER_LIFETIME_MS)
                    .ok_or(StoreError::Clock)?,
                bits: if request.purpose == WorkPurpose::SIGNUP {
                    // However pressure, load, repeats and source add up, a
                    // phone still finishes a signup in reasonable time.
                    self.work_bits(request.purpose, now)?
                        .max(floor)
                        .min(super::policy::SIGNUP_MAX_BITS)
                        .max(store_floor)
                } else {
                    self.work_bits(request.purpose, now)?.max(floor)
                },
                nonce,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )?;
        Ok(WorkChallengeReply {
            offer: CanonicalBytes::from_value(&offer)?,
            ext: Default::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    //! Purpose pressure is independent and advances only on minute boundaries.
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn utilization_enables_bounded_work_and_quiet_minutes_reduce_it() {
        let policy = WorkPolicy::default();
        assert_eq!(policy.bits(WorkPurpose::REQUEST, 0).unwrap(), 0);
        policy.record(WorkPurpose::REQUEST, 0, Duration::from_millis(45_001));
        assert_eq!(policy.bits(WorkPurpose::REQUEST, 60_000).unwrap(), 8);
        assert_eq!(policy.bits(WorkPurpose::SIGNUP, 60_000).unwrap(), 0);
        for minute in 1..=20 {
            policy.record(
                WorkPurpose::REQUEST,
                minute * 60_000,
                Duration::from_millis(45_001),
            );
            policy
                .bits(WorkPurpose::REQUEST, (minute + 1) * 60_000)
                .unwrap();
        }
        assert_eq!(policy.bits(WorkPurpose::REQUEST, 21 * 60_000).unwrap(), 20);
        assert_eq!(policy.bits(WorkPurpose::REQUEST, 26 * 60_000).unwrap(), 19);
    }
}

#[cfg(test)]
mod attempt_tests;
