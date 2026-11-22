//! One account-wide bounded download opportunity; all triggers share its lease.
//! Store failures remain local, numeric cursors never acknowledge an item (I03).

mod budget;
mod record_opportunity;
pub(crate) use record_opportunity::RecordOpportunity;
mod contracts;
mod error;
mod local_work;
mod operations;
mod opportunity;
mod own;
pub use opportunity::FetchOpportunity;
pub(crate) use opportunity::MAX_WORK_SOLVE_TIME;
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
    /// A transient visit failure can continue inside the owner's finite foreground series.
    pub network_retry_after_ms: Option<u64>,
}
impl FetchReport {
    pub(crate) fn empty() -> Self {
        Self {
            items: 0,
            charged_bytes: 0,
            bodies: 0,
            acknowledged: 0,
            issues: Vec::new(),
            stop: FetchStop::Idle,
            network_retry_after_ms: None,
        }
    }
}

struct InFlight {
    busy: Arc<AtomicBool>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    settled: tokio::sync::watch::Sender<()>,
}
impl Drop for InFlight {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

/// A clone retained by each admitted blocking receive job. The account remains
/// single-flight until the last job finishes even when its async waiter is gone.
#[derive(Clone)]
pub struct FetchLease(Arc<InFlight>);
impl FetchLease {
    /// Closes when this opportunity and its detached blocking jobs release their leases.
    pub(crate) fn completion(&self) -> tokio::sync::watch::Receiver<()> {
        self.0.settled.subscribe()
    }
    /// Account work is still admitted while this token is alive.
    pub fn is_active(&self) -> bool {
        self.0.busy.load(Ordering::Acquire)
    }
}

struct Shared {
    account: AccountId,
    busy: Arc<AtomicBool>,
    admission: Arc<tokio::sync::Semaphore>,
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
            admission: Arc::new(tokio::sync::Semaphore::new(1)),
            preferred: AtomicUsize::new(0),
            cursors: Mutex::new(Vec::new()),
        }))
    }
    /// Account owning this single-flight coordinator.
    pub fn account(&self) -> AccountId {
        self.0.account
    }
    fn enter(&self) -> Result<FetchLease, FetchError> {
        let permit = Arc::clone(&self.0.admission)
            .try_acquire_owned()
            .map_err(|_| FetchError::Busy)?;
        Ok(self.admit(permit))
    }
    fn admit(&self, permit: tokio::sync::OwnedSemaphorePermit) -> FetchLease {
        self.0.busy.store(true, Ordering::Release);
        FetchLease(Arc::new(InFlight {
            busy: Arc::clone(&self.0.busy),
            _permit: permit,
            settled: tokio::sync::watch::channel(()).0,
        }))
    }
    /// Queues fairly within this attempt's original deadline; contention does not
    /// become a transport failure or mint another ten-second allowance.
    pub async fn begin_wait(&self) -> Result<FetchOpportunity, FetchError> {
        let deadline = tokio::time::Instant::now() + MAX_FETCH_TIME;
        self.begin_until(deadline).await
    }
    pub(crate) async fn begin_until(
        &self,
        deadline: tokio::time::Instant,
    ) -> Result<FetchOpportunity, FetchError> {
        let permit =
            tokio::time::timeout_at(deadline, Arc::clone(&self.0.admission).acquire_owned())
                .await
                .map_err(|_| FetchError::Busy)?
                .map_err(|_| FetchError::Poisoned)?;
        let mut opportunity = FetchOpportunity::new(self.account(), self.admit(permit));
        opportunity.deadline = deadline;
        Ok(opportunity)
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
        opportunity.account() == self.account()
            && Arc::ptr_eq(&opportunity.lease.0.busy, &self.0.busy)
    }
    /// Continues an already admitted opportunity without resetting its time or
    /// byte allowances. Setup and detached blocking jobs share the same lease.
    pub async fn opportunity_with<T: FetchTransport, R: FetchReceiver>(
        &self,
        mut opportunity: FetchOpportunity,
        stores: &[T],
        receiver: &mut R,
        entropy: &mut impl EntropySource,
    ) -> Result<FetchReport, FetchError> {
        self.continue_opportunity(&mut opportunity, stores, receiver, entropy)
            .await
    }
    /// Leaves the original remaining allowance available for bounded local replay.
    pub(crate) async fn continue_opportunity<T: FetchTransport, R: FetchReceiver>(
        &self,
        opportunity: &mut FetchOpportunity,
        stores: &[T],
        receiver: &mut R,
        entropy: &mut impl EntropySource,
    ) -> Result<FetchReport, FetchError> {
        if !self.owns(opportunity) {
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
        let lease = opportunity.lease();
        let deadline = opportunity.deadline();
        // Cancellation must not leave a fresh allowance in the borrowed token.
        let budget = std::mem::replace(&mut opportunity.budget, budget::Budget::exhausted());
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
            opportunity.budget = turn.budget;
            return Ok(turn.report);
        }
        let preference = self.0.preferred.fetch_add(1, Ordering::Relaxed) % stores.len();
        let result = tokio::time::timeout_at(
            deadline,
            run::run(
                stores, receiver, entropy, &lease, preference, deadline, &mut turn,
            ),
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
        opportunity.budget = turn.budget;
        Ok(turn.report)
    }
}

#[cfg(test)]
pub(crate) mod tests;
