//! A friend operation waits for a relationship publication in flight instead of failing on it
//! (SW-23, swarm s7: a friend request sent while another contact's acceptance was being
//! published failed with `PublicationInFlight`). Such a publication holds its gate until it
//! publishes its own account view, and every ordinary rebuild is refused meanwhile, so the
//! operation's reads of the view before it writes anything wait for the publication to settle
//! -- published, or ended with a hold -- and read again. The gate itself never opens early.
//!
//! Settling is signalled, never polled: each publication that closes its gate bumps a
//! generation here. A publication whose live attempt failed is the publication runtime's to
//! finish, so a waiting operation wakes it. The wait is bounded; past it the operation fails
//! as before.

use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::ids::AccountId;
use hub_viewbase::ValidatedAccountViewCheckpoint;
use tokio::runtime::{Handle, RuntimeFlavor};

use crate::{AccountViewPublicationError, HubApp, RebuildAccountViewError};

/// How long one read of a friend operation waits in all for publications in flight. A live
/// publication takes milliseconds; the runtime retries a failed one within seconds.
const SETTLE_WAIT: Duration = Duration::from_secs(10);

/// Counts the relationship publications that closed their gate, so a waiter learns of each.
#[derive(Default)]
pub(crate) struct RelationshipPublicationSettlement {
    generation: Mutex<u64>,
    settled: Condvar,
}

impl RelationshipPublicationSettlement {
    fn generation(&self) -> u64 {
        *self
            .generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A relationship publication closed its gate.
    pub(crate) fn notify(&self) {
        let mut generation = self
            .generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *generation = generation.wrapping_add(1);
        self.settled.notify_all();
    }

    /// Blocks until a publication settles after `seen` was read, or `deadline` passes; true
    /// when one did.
    fn wait_past(&self, seen: u64, deadline: Instant) -> bool {
        let mut generation = self
            .generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *generation == seen {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            generation = self
                .settled
                .wait_timeout(generation, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// Whether a friend operation's read waits for a relationship publication in flight to settle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettleWait {
    Wait,
    /// The caller holds the account's friend admission lock: the refusal stands at once, so no
    /// lock is held across the wait.
    Skip,
}

impl HubApp {
    /// Runs `read`, a friend operation's read of `account_id`'s view before it writes, again
    /// each time a relationship publication in flight settles, while a publication's gate
    /// refuses it -- at most [`SETTLE_WAIT`] in all, then its refusal stands.
    pub(crate) fn behind_relationship_publications<T>(
        &self,
        account_id: AccountId,
        read: impl FnMut() -> Result<T, RebuildAccountViewError>,
    ) -> Result<T, RebuildAccountViewError> {
        self.settled_read(account_id, SettleWait::Wait, read)
    }

    /// [`Self::behind_relationship_publications`], or `read` once under [`SettleWait::Skip`].
    pub(crate) fn settled_read<T>(
        &self,
        account_id: AccountId,
        wait: SettleWait,
        mut read: impl FnMut() -> Result<T, RebuildAccountViewError>,
    ) -> Result<T, RebuildAccountViewError> {
        let deadline = Instant::now() + SETTLE_WAIT;
        loop {
            let seen = self.relationship_publication_settlement.generation();
            match read() {
                Err(error)
                    if wait == SettleWait::Wait
                        && error.publication_in_flight()
                        && self.wait_for_relationship_publication(account_id, seen, deadline) => {}
                result => return result,
            }
        }
    }

    /// The one read of `account_id`'s current view and its receipt a friend operation makes
    /// before it writes: the published view while current, else rebuilt, behind publications
    /// in flight as `wait` says. After its own durable write it reads
    /// [`Self::account_view_after_write`] instead.
    pub(crate) fn friend_view(
        &self,
        account_id: AccountId,
        wait: SettleWait,
    ) -> Result<
        (
            Arc<ValidatedAccountViewCheckpoint>,
            hub_store::PublishedAccountViewReceipt,
        ),
        RebuildAccountViewError,
    > {
        self.settled_read(account_id, wait, || self.action_projection(account_id))
    }

    /// `account_id`'s view after a friend operation's own durable write: rebuilt and
    /// published, or, when that is refused -- a relationship publication that began meanwhile
    /// holds its gate -- read from a fold of the same evidence, as the Space directory does;
    /// that publication publishes the view (SW-26).
    pub(crate) fn account_view_after_write(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<ValidatedAccountViewCheckpoint>, RebuildAccountViewError> {
        match self.rebuild_account_view_preparation(account_id) {
            Ok(rebuilt) => Ok(rebuilt.checkpoint),
            Err(error) => Ok(
                crate::account_view_publication::prepare_account_view_for_reading(
                    self.store(),
                    account_id,
                    None,
                )
                .map_err(|_| error)?
                .checkpoint,
            ),
        }
    }

    fn wait_for_relationship_publication(
        &self,
        account_id: AccountId,
        seen: u64,
        deadline: Instant,
    ) -> bool {
        // A publication whose live attempt failed waits for the runtime's next pass.
        self.relationship_publication_wakes
            .signal_settle(account_id);
        #[cfg(test)]
        run_before_publication_wait_hook();
        let settlement = &self.relationship_publication_settlement;
        match Handle::try_current() {
            // As `crate::run_store_work`: the worker's other tasks move to another thread.
            Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| settlement.wait_past(seen, deadline))
            }
            // On a current-thread runtime nothing could settle it while this thread waits.
            Ok(_) => false,
            Err(_) => settlement.wait_past(seen, deadline),
        }
    }
}

impl RebuildAccountViewError {
    /// Whether a relationship publication in flight refused this rebuild (SW-23).
    pub(crate) fn publication_in_flight(&self) -> bool {
        matches!(
            self,
            Self::Prepare(error) if matches!(
                error.as_ref(),
                AccountViewPublicationError::Store(
                    hub_store::AccountViewEvidenceStoreError::PublicationInFlight
                )
            )
        )
    }
}

#[cfg(test)]
thread_local! {
    static BEFORE_PUBLICATION_WAIT_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only: runs `hook` once, on this thread, when an operation next starts waiting for a
/// relationship publication in flight.
#[cfg(test)]
pub(crate) fn set_before_publication_wait_hook(hook: Box<dyn FnOnce()>) {
    BEFORE_PUBLICATION_WAIT_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
fn run_before_publication_wait_hook() {
    if let Some(hook) = BEFORE_PUBLICATION_WAIT_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

#[cfg(test)]
thread_local! {
    static BETWEEN_READS_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only: runs `hook` once, on this thread, when a friend operation next passes between
/// two of its reads of the view: an acceptance between its reservation and its read of the
/// request, a removal between its check for friendships and the removal's own read of them.
#[cfg(test)]
pub(crate) fn set_between_reads_hook(hook: Box<dyn FnOnce()>) {
    BETWEEN_READS_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
pub(crate) fn run_between_reads_hook() {
    if let Some(hook) = BETWEEN_READS_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}
