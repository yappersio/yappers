//! One account-wide bounded download opportunity; all triggers share its lease.
//! Store failures remain local, numeric cursors never acknowledge an item (I03).

mod budget;
mod record_opportunity;
pub(crate) use record_opportunity::RecordOpportunity;
mod contracts;
mod error;
mod operations;
mod opportunity;
mod own;
pub use opportunity::FetchOpportunity;
mod run;

pub use budget::{MAX_FETCH_BYTES, MAX_FETCH_ITEMS, MAX_FETCH_TIME};
pub use contracts::{FetchEndpoint, FetchReceiver, FetchReply, FetchTransport, ReceivePlan};
pub use error::{FetchError, FetchIssue, FetchIssueKind};

use hub_core::{ids::AccountId, mailbox::ids::StoreId};
use hub_crypto::EntropySource;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// Why a single finite opportunity stopped; another trigger is required to resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchStop {
    /// Available pages were visited or unavailable destinations were isolated.
    Idle,
    /// At most 64 distinct store/copy pairs were inspected or acknowledged.
    Items,
    /// No further operation fits the common complete-wire allowance.
    Bytes,
    /// The ten-second total deadline ended this opportunity.
    Deadline,
}

/// Bounded opportunity observations; none implies application delivery by itself.
#[derive(Clone, Debug)]
pub struct FetchReport {
    /// Distinct store/copy pairs inspected, including ACK-only work.
    pub items: usize,
    /// Application wire bytes charged. Failed partial exchanges retain their
    /// reserved upper bound because their actual received byte count is uncertain.
    pub charged_bytes: usize,
    /// Bodies passed to the durable category-specific receive pipeline.
    pub bodies: usize,
    /// Per-store dispositions confirmed and durably settled.
    pub acknowledged: usize,
    /// Scoped diagnostic categories, at most one of each kind per store.
    pub issues: Vec<FetchIssue>,
    /// Finite stop reason, with no hidden polling/reschedule behavior.
    pub stop: FetchStop,
}

struct InFlight(Arc<AtomicBool>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// A clone retained by each admitted blocking receive job. The account remains
/// single-flight until the last job finishes even when its async waiter is gone.
#[derive(Clone)]
pub struct FetchLease(Arc<InFlight>);
impl FetchLease {
    /// Account work is still admitted while this token is alive.
    pub fn is_active(&self) -> bool {
        self.0.0.load(Ordering::Acquire)
    }
}

struct Shared {
    account: AccountId,
    busy: Arc<AtomicBool>,
    preferred: AtomicUsize,
    cursors: Mutex<Vec<(StoreId, u64)>>,
}

/// Shared by push, foreground, reconnect and desktop-idle triggers for one account.
/// Construct once in the account runtime and clone it into those trigger paths.
#[derive(Clone)]
pub struct FetchCoordinator(Arc<Shared>);
impl FetchCoordinator {
    /// Creates an account runtime's coordinator. Restart begins at sequence zero,
    /// revisiting unresolved earlier items regardless of any prior scan hint.
    pub fn new(account: AccountId) -> Self {
        Self(Arc::new(Shared {
            account,
            busy: Arc::new(AtomicBool::new(false)),
            preferred: AtomicUsize::new(0),
            cursors: Mutex::new(Vec::new()),
        }))
    }
    /// Account owning this single-flight coordinator.
    pub fn account(&self) -> AccountId {
        self.0.account
    }
    fn enter(&self) -> Result<FetchLease, FetchError> {
        self.0
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| FetchError::Busy)?;
        Ok(FetchLease(Arc::new(InFlight(Arc::clone(&self.0.busy)))))
    }
    /// Runs one opportunity across one or two already authenticated stores.
    /// All network/receive effects share the ten-second deadline, 64-item and
    /// one-MiB budget. No full authority fetch or phone polling is started.
    pub async fn opportunity<T: FetchTransport, R: FetchReceiver>(
        &self,
        stores: &[T],
        receiver: &mut R,
        entropy: &mut impl EntropySource,
    ) -> Result<FetchReport, FetchError> {
        self.opportunity_with(self.begin()?, stores, receiver, entropy)
            .await
    }
    /// Admits the account before connection/Auth setup starts. Phone callers use
    /// this token's deadline and Auth helper through the complete fetch turn.
    pub fn begin(&self) -> Result<FetchOpportunity, FetchError> {
        Ok(FetchOpportunity::new(self.account(), self.enter()?))
    }
    /// Checks that this coordinator minted the retained account opportunity.
    pub(crate) fn owns(&self, opportunity: &FetchOpportunity) -> bool {
        opportunity.account() == self.account() && Arc::ptr_eq(&opportunity.lease.0.0, &self.0.busy)
    }
    /// Continues an already admitted opportunity without resetting its time or
    /// byte allowances. Setup and detached blocking jobs share the same lease.
    pub async fn opportunity_with<T: FetchTransport, R: FetchReceiver>(
        &self,
        opportunity: FetchOpportunity,
        stores: &[T],
        receiver: &mut R,
        entropy: &mut impl EntropySource,
    ) -> Result<FetchReport, FetchError> {
        if !self.owns(&opportunity) {
            return Err(FetchError::Identity);
        }
        if stores.is_empty()
            || stores.len() > 2
            || (stores.len() == 2
                && stores.first().map(FetchTransport::store_id)
                    == stores.last().map(FetchTransport::store_id))
        {
            return Err(FetchError::Identity);
        }
        let FetchOpportunity {
            lease,
            deadline,
            budget,
            ..
        } = opportunity;
        let old = self
            .0
            .cursors
            .lock()
            .map_err(|_| FetchError::Poisoned)?
            .clone();
        let mut turn = run::Turn::new(stores, &old);
        turn.budget = budget;
        if tokio::time::Instant::now() >= deadline {
            turn.report.stop = FetchStop::Deadline;
            turn.report.charged_bytes = MAX_FETCH_BYTES - turn.budget.bytes;
            return Ok(turn.report);
        }
        let preference = self.0.preferred.fetch_add(1, Ordering::Relaxed) % stores.len();
        let result = tokio::time::timeout_at(
            deadline,
            run::run(stores, receiver, entropy, &lease, preference, &mut turn),
        )
        .await;
        match result {
            Err(_) => turn.report.stop = FetchStop::Deadline,
            Ok(Err(FetchError::Budget)) => turn.report.stop = FetchStop::Bytes,
            Ok(Err(error)) => return Err(error),
            Ok(Ok(())) => {}
        }
        *self.0.cursors.lock().map_err(|_| FetchError::Poisoned)? = turn.cursors;
        turn.report.items = MAX_FETCH_ITEMS - turn.budget.items;
        turn.report.charged_bytes = MAX_FETCH_BYTES - turn.budget.bytes;
        Ok(turn.report)
    }
}

#[cfg(test)]
pub(crate) mod tests;
