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
    pub(crate) fn generation(&self) -> u64 {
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

    /// [`Self::settled_read`] for a decision about one peer: while that pair's relationship
    /// publication gate is held, the read is refused as `PublicationInFlight` and waits like a
    /// refused rebuild, so a decision never validates against the pre-publication contact.
    pub(crate) fn settled_peer_read<T>(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
        wait: SettleWait,
        mut read: impl FnMut() -> Result<T, RebuildAccountViewError>,
    ) -> Result<T, RebuildAccountViewError> {
        self.settled_read(account_id, wait, || {
            let gate = self
                .store()
                .relationships()
                .peer_publication_gate(account_id, peer_account)
                .map_err(|error| {
                    RebuildAccountViewError::Store(
                        hub_store::AccountViewCheckpointStoreError::Relationship(error),
                    )
                })?;
            if gate != 0 {
                return Err(RebuildAccountViewError::Prepare(Box::new(
                    AccountViewPublicationError::Store(
                        hub_store::AccountViewEvidenceStoreError::PublicationInFlight,
                    ),
                )));
            }
            read()
        })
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
    /// that publication publishes the view (SW-26). Another local write that moves the view
    /// between its publication and this read (many accepts of one account at once) is read the
    /// same way: the caller's write is durable, so it must never be reported as one that lost
    /// and may be made again.
    pub(crate) fn account_view_after_write(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<ValidatedAccountViewCheckpoint>, RebuildAccountViewError> {
        let mut error = match self.current_view(account_id) {
            Ok(_) => match self.published_view_after_write(account_id) {
                Ok(validated) => return Ok(validated),
                Err(error) => error,
            },
            Err(error) => error,
        };
        // Review minor 4: another write that moved the view published a newer one: read that
        // (remembered, a point read) before folding, so contended accepts do not each pay a fold.
        for _ in 0..2 {
            if !error.view_moved() {
                break;
            }
            match self
                .current_view(account_id)
                .and_then(|_| self.published_view_after_write(account_id))
            {
                Ok(validated) => return Ok(validated),
                Err(next) => error = next,
            }
        }
        // Only contention falls back to the fold -- a publication in flight (it publishes the
        // view itself), or a view that kept moving. Any other error is the caller's to see.
        if !(error.publication_in_flight() || error.view_moved()) {
            return Err(error);
        }
        Ok(
            crate::account_view_publication::prepare_account_view_for_reading(
                self.store(),
                account_id,
                None,
            )
            .map_err(|_| error)?
            .checkpoint,
        )
    }

    /// The view the store holds as current, validated with a fresh receipt; `CandidateChanged`
    /// or `CandidateMismatch` when another write moved it since it was published.
    fn published_view_after_write(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<ValidatedAccountViewCheckpoint>, RebuildAccountViewError> {
        let checkpoint = self
            .store()
            .account_views()
            .materialize_current_checkpoint(account_id)?
            .ok_or(RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateChanged,
            ))?;
        let (validated, receipt) = self
            .store()
            .account_views()
            .validated_view_for_checkpoint((*checkpoint).clone())?;
        self.remember_network_route_projection(Arc::clone(&validated), receipt);
        Ok(validated)
    }

    /// The block standing for `peer_account` after a friend operation's own durable write: the
    /// per-peer refresh publishes the moved rows and the block index answers with a point read,
    /// so a block or an unblock never materializes the whole view. When a relationship
    /// publication in flight refuses the refresh, it is read from a fold of the same evidence,
    /// as [`Self::account_view_after_write`] does.
    pub(crate) fn account_block_after_write(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<hub_core::ids::OperationId>, RebuildAccountViewError> {
        match self.current_view(account_id) {
            Ok(_) => self.account_block(account_id, peer_account),
            Err(error) => Ok(
                crate::account_view_publication::prepare_account_view_for_reading(
                    self.store(),
                    account_id,
                    None,
                )
                .map_err(|_| error)?
                .checkpoint
                .blocks()
                .get(&peer_account)
                .copied(),
            ),
        }
    }

    pub(crate) fn wait_for_relationship_publication(
        &self,
        account_id: AccountId,
        seen: u64,
        deadline: Instant,
    ) -> bool {
        // A publication whose live attempt failed waits for the runtime's next pass.
        self.relationship_publication_wakes
            .signal_settle(account_id);
        #[cfg(test)]
        crate::friend_test_hooks::here(crate::friend_test_hooks::Here::BeforePublicationWait);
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
    /// Whether another write moved the view between its publication and this read.
    pub(crate) fn view_moved(&self) -> bool {
        matches!(
            self,
            Self::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateChanged
                    | hub_store::AccountViewCheckpointStoreError::CandidateMismatch
            )
        )
    }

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
mod tests {
    use super::*;
    use hub_store::AccountViewCheckpointStoreError;

    /// Review minor 4 (bdb89f4e4): only a view another write moved, or a publication in flight,
    /// is contention the read after a write may fold over; any other refusal is the caller's.
    #[test]
    fn only_contention_counts_as_a_moved_view() {
        for (error, moved) in [
            (AccountViewCheckpointStoreError::CandidateChanged, true),
            (AccountViewCheckpointStoreError::CandidateMismatch, true),
            (AccountViewCheckpointStoreError::InvalidCheckpoint, false),
            (AccountViewCheckpointStoreError::UsageMismatch, false),
        ] {
            let error = RebuildAccountViewError::Store(error);
            assert_eq!(error.view_moved(), moved, "{error:?}");
            assert!(!error.publication_in_flight(), "{error:?}");
        }
    }

    /// An uncontended write reads the published view with a point read and folds nothing.
    #[test]
    fn a_write_without_contention_reads_the_published_view_without_a_fold() {
        let account = crate::friend_test_support::account::Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            31,
        );
        account.app.current_view(account.id).unwrap();
        let _ = crate::account_view_publication::take_whole_account_folds_for_test();
        account.app.account_view_after_write(account.id).unwrap();
        assert_eq!(
            crate::account_view_publication::take_whole_account_folds_for_test(),
            0
        );
    }
}
