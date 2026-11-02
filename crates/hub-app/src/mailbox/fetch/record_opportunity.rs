//! An admitted setup transfers its remaining byte/time allowance to record reads.
//! Reservations survive cancellation and detached blocking work retains the lease.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::{FetchError, FetchLease, FetchOpportunity, budget::Budget};
use hub_core::{
    codec::encode_canonical_body, frame::FRAME_HEADER_LEN, ids::AccountId,
    mailbox::ops::MailboxFrame,
};
use std::sync::Mutex;

/// Read-only account opportunity after Describe/Auth; it cannot be reused for setup.
pub(crate) struct RecordOpportunity {
    account: AccountId,
    lease: FetchLease,
    deadline: tokio::time::Instant,
    budget: Mutex<Budget>,
}
impl FetchOpportunity {
    /// Consumes setup admission, preserving its exact remaining budget and deadline.
    pub(crate) fn into_records(self) -> RecordOpportunity {
        RecordOpportunity {
            account: self.account,
            lease: self.lease,
            deadline: self.deadline,
            budget: Mutex::new(self.budget),
        }
    }
}
impl RecordOpportunity {
    /// Account that already owns the shared single-flight token.
    pub(crate) fn account(&self) -> AccountId {
        self.account
    }
    /// Original deadline, including all prior setup time.
    pub(crate) fn deadline(&self) -> tokio::time::Instant {
        self.deadline
    }
    /// Retained by each detached blocking reservation/staging/verification job.
    pub(crate) fn lease(&self) -> FetchLease {
        self.lease.clone()
    }
    /// Reserves the complete request and at most the remaining reply bytes before I/O.
    pub(crate) fn reserve(
        &self,
        frame: &MailboxFrame,
        maximum: usize,
    ) -> Result<usize, FetchError> {
        if maximum == 0 {
            return Err(FetchError::Budget);
        }
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let request = encode_canonical_body(frame)?
            .len()
            .checked_add(FRAME_HEADER_LEN)
            .ok_or(FetchError::Budget)?;
        let mut budget = self.budget.lock().map_err(|_| FetchError::Poisoned)?;
        let allowance = budget
            .bytes
            .checked_sub(request)
            .filter(|bytes| *bytes > 0)
            .ok_or(FetchError::Budget)?
            .min(maximum);
        budget.reserve(frame, allowance)
    }
    /// Refunds only bytes demonstrably not received; failed/cancelled reads keep their charge.
    pub(crate) fn complete(&self, reserved: usize, actual: usize) -> Result<(), FetchError> {
        self.budget
            .lock()
            .map_err(|_| FetchError::Poisoned)?
            .complete(reserved, actual)
    }
}

#[cfg(test)]
mod tests {
    //! Setup, cancellation, record framing and detached work retain one original allowance.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::mailbox::fetch::{FetchCoordinator, MAX_FETCH_BYTES};
    use hub_core::{bounded::BoundedBytes, mailbox::ops::FrameKind};
    fn frame(id: u8) -> MailboxFrame {
        MailboxFrame {
            kind: FrameKind::RECORD_GET,
            request_id: [id; 16],
            payload: BoundedBytes::new(vec![1; 48]).unwrap(),
            ext: Default::default(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn record_transfer_keeps_setup_bytes_original_deadline_and_cancelled_reservations() {
        let coordinator = FetchCoordinator::new(AccountId::from_bytes([1; 32]));
        let mut setup = coordinator.begin().unwrap();
        let until = setup.deadline();
        let query = frame(1);
        let request = encode_canonical_body(&query).unwrap().len() + FRAME_HEADER_LEN;
        setup.budget.reserve(&query, 1000).unwrap();
        let records = setup.into_records();
        assert_eq!(records.deadline(), until);
        let available = records.reserve(&frame(2), MAX_FETCH_BYTES).unwrap();
        assert_eq!(available, MAX_FETCH_BYTES - request - 1000 - request);
        assert!(matches!(
            records.reserve(&frame(3), 10),
            Err(FetchError::Budget)
        ));
        records.complete(available, 200).unwrap();
        let second = records.reserve(&frame(4), MAX_FETCH_BYTES).unwrap();
        assert_eq!(second, available - 200 - request);
        // Failed/cancelled I/O never invokes complete, so the reservation remains spent.
        assert!(matches!(
            records.reserve(&frame(5), 1),
            Err(FetchError::Budget)
        ));
        assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
        tokio::time::advance(until.saturating_duration_since(tokio::time::Instant::now())).await;
        assert!(matches!(
            records.reserve(&frame(6), 1),
            Err(FetchError::Deadline)
        ));
    }

    #[test]
    fn record_owner_drop_cannot_release_a_lease_held_by_detached_verification() {
        let coordinator = FetchCoordinator::new(AccountId::from_bytes([1; 32]));
        let records = coordinator.begin().unwrap().into_records();
        let retained = records.lease();
        drop(records);
        assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
        drop(retained);
        assert!(coordinator.begin().is_ok());
    }
}
