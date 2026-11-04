//! Finite foreground record acquisition over already-routed shared mailbox sessions.
//! This coordinator never dials, polls, installs membership or runs in a notification wake.
mod run;
mod source;
#[cfg(test)]
pub(crate) mod tests;
mod wire;
use super::authority::{AuthorityError, LatestAuthority};
/// Guarded exact record response, sharing the existing envelope and wire-accounting contract.
pub use super::fetch::FetchReply as RecordReply;
use hub_core::{codec::CanonicalWireError, ids::AccountId, mailbox::authority::AuthorityLocator};
use hub_store::mailbox::MailboxError;
pub use hub_store::mailbox::acquisition::AcquisitionMode;
pub use source::{PinnedRecordSource, RecordSource};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

/// At most four encrypted page responses, including latest-head rechecks, per opportunity.
pub const MAX_ACQUISITION_PAGES: usize = 4;
/// One foreground record family; pinned retrieval never yields a latest-membership witness.
pub enum AcquisitionFamily {
    /// Fresh membership for setup, ticket installation or preparing an outbound message.
    LatestAuthority(AuthorityLocator),
    /// Immutable older authority evidence, without first-contact membership permission.
    PinnedAuthority(AuthorityLocator),
    /// Owner-authenticated recovery staging; a separate installer establishes account state.
    Recovery {
        /// None selects latest; Some selects immutable recovery evidence.
        record_id: Option<[u8; 32]>,
    },
}
/// Caller-owned durable identity and disposable continuation for one explicit opportunity.
pub struct AcquisitionRequest {
    /// Local cache/staging account.
    pub account: AccountId,
    /// Expected account named by the complete decrypted record.
    pub peer: AccountId,
    /// Stable parent attempt; each source/candidate derives a distinct local staging identity.
    pub attempt: [u8; 16],
    /// Last returned staging job, if any; reconnect resumes its first missing page.
    pub resume: Option<[u8; 16]>,
    /// Latest, pinned or owner recovery acquisition.
    pub family: AcquisitionFamily,
    /// Automatic daily budget or an explicit user's separate bounded retry.
    pub mode: AcquisitionMode,
}
/// Progress never implies account membership until a closed verified witness is returned.
pub enum AcquisitionState {
    /// Another explicit foreground opportunity may resume this staged candidate.
    Pending,
    /// Exact encrypted framing is complete; the recovery/pinned consumer still verifies it.
    Staged,
    /// Complete current membership, after a same-source latest-head recheck.
    Latest(Box<LatestAuthority>),
}
/// One finite turn result; persisted staging survives cancellation or application restart.
pub struct AcquisitionTurn {
    /// Durable encrypted candidate to pass as the next resume value.
    pub job: [u8; 16],
    /// Number of successful encrypted page responses in this opportunity.
    pub pages: usize,
    /// Complete verified latest authority or bounded acquisition progress.
    pub state: AcquisitionState,
}
/// A scoped refusal leaves all existing encrypted staging and accepted history untouched.
#[derive(Debug, thiserror::Error)]
pub enum AcquisitionError {
    /// Local durable capacity, budget, staged bytes or CAS failed.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Current transport refused, timed out or returned a mismatched response.
    #[error(transparent)]
    Transport(#[from] hub_net::protocols::mailbox::ClientError),
    /// Future or malformed canonical data is not a successful page.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Complete authority cryptographic/governance verification failed.
    #[error(transparent)]
    Authority(#[from] AuthorityError),
    /// Fresh local request identity generation failed.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    /// Required source/pin/latest binding differed, including a changed current head.
    #[error("record acquisition source or current head changed")]
    Binding,
    /// Exact future response was durably retained; retry only after format change or explicit retry.
    #[error("record acquisition requires unsupported response semantics")]
    Unsupported,
    /// One contact or both global foreground lanes are already occupied.
    #[error("record acquisition concurrency allowance exhausted")]
    Busy,
    /// A bounded blocking job was cancelled or failed.
    #[error("record acquisition blocking job failed")]
    Blocking,
}
type Active = BTreeSet<(AccountId, AccountId)>;
struct LeaseInner {
    active: Arc<Mutex<Active>>,
    key: (AccountId, AccountId),
    changed: tokio::sync::watch::Sender<()>,
    _account: Option<super::fetch::FetchLease>,
}
impl Drop for LeaseInner {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.key);
            self.changed.send_replace(());
        }
    }
}
#[derive(Clone)]
pub(crate) struct Lease {
    _inner: Arc<LeaseInner>,
    deadline: tokio::time::Instant,
}
/// One application-owned coordinator shared across account runtimes and setup flows.
/// Clones share the global two-fetch limit and exact per-contact single-flight guard.
#[derive(Clone)]
pub struct AcquisitionCoordinator {
    active: Arc<Mutex<Active>>,
    changed: tokio::sync::watch::Sender<()>,
}
impl Default for AcquisitionCoordinator {
    fn default() -> Self {
        Self {
            active: Default::default(),
            changed: tokio::sync::watch::channel(()).0,
        }
    }
}
impl AcquisitionCoordinator {
    /// Creates the shared foreground coordinator without starting background activity.
    pub fn new() -> Self {
        Self::default()
    }
    /// Holds the shared foreground lane before bounded connection setup begins.
    pub(crate) fn enter(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<Lease, AcquisitionError> {
        self.enter_with_account(account, peer, None)
    }
    /// Keeps the original account opportunity through detached record/staging jobs.
    pub(crate) fn enter_fetch(
        &self,
        opportunity: &super::fetch::FetchOpportunity,
        peer: AccountId,
    ) -> Result<Lease, AcquisitionError> {
        self.enter_with_account(opportunity.account(), peer, Some(opportunity))
    }
    /// Waits for foreground contention within the caller's original deadline.
    pub(crate) async fn enter_until(
        &self,
        account: AccountId,
        peer: AccountId,
        deadline: tokio::time::Instant,
    ) -> Result<Lease, AcquisitionError> {
        self.wait_until(account, peer, None, deadline).await
    }
    /// Retains the account admission while waiting for the shared record allowance.
    pub(crate) async fn enter_fetch_until(
        &self,
        opportunity: &super::fetch::FetchOpportunity,
        peer: AccountId,
    ) -> Result<Lease, AcquisitionError> {
        self.wait_until(
            opportunity.account(),
            peer,
            Some(opportunity),
            opportunity.deadline(),
        )
        .await
    }
    async fn wait_until(
        &self,
        account: AccountId,
        peer: AccountId,
        opportunity: Option<&super::fetch::FetchOpportunity>,
        deadline: tokio::time::Instant,
    ) -> Result<Lease, AcquisitionError> {
        // Subscribe before checking admission so the last detached job cannot release
        // its lease between a Busy result and registration of this waiter.
        let mut changed = self.changed.subscribe();
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(hub_net::protocols::mailbox::ClientError::Timeout.into());
            }
            match self.enter_with_account(account, peer, opportunity) {
                Ok(mut lease) => {
                    lease.deadline = deadline;
                    return Ok(lease);
                }
                Err(AcquisitionError::Busy) => {
                    tokio::time::timeout_at(deadline, changed.changed())
                        .await
                        .map_err(|_| hub_net::protocols::mailbox::ClientError::Timeout)?
                        .map_err(|_| AcquisitionError::Blocking)?;
                }
                Err(error) => return Err(error),
            }
        }
    }
    fn enter_with_account(
        &self,
        account: AccountId,
        peer: AccountId,
        opportunity: Option<&super::fetch::FetchOpportunity>,
    ) -> Result<Lease, AcquisitionError> {
        let mut active = self.active.lock().map_err(|_| AcquisitionError::Busy)?;
        if active.len() >= 2 || !active.insert((account, peer)) {
            return Err(AcquisitionError::Busy);
        }
        Ok(Lease {
            _inner: Arc::new(LeaseInner {
                active: Arc::clone(&self.active),
                key: (account, peer),
                changed: self.changed.clone(),
                _account: opportunity.map(super::fetch::FetchOpportunity::lease),
            }),
            deadline: opportunity.map_or_else(
                || tokio::time::Instant::now() + super::fetch::MAX_FETCH_TIME,
                super::fetch::FetchOpportunity::deadline,
            ),
        })
    }
    pub(super) fn owns(&self, lease: &Lease, account: AccountId, peer: AccountId) -> bool {
        Arc::ptr_eq(&self.active, &lease._inner.active) && lease._inner.key == (account, peer)
    }
}
pub(super) async fn blocking<T: Send + 'static>(
    store: Arc<hub_store::Store>,
    lease: Lease,
    work: impl FnOnce(&hub_store::Store) -> Result<T, AcquisitionError> + Send + 'static,
) -> Result<T, AcquisitionError> {
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        work(&store)
    })
    .await
    .map_err(|_| AcquisitionError::Blocking)?
}
