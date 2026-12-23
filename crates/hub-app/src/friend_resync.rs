//! Test round 2026-10-15 #32: a friend request from an account this one already holds as an
//! accepted friend is a re-sync, not a new friendship. A device of that account was restored
//! from its words, or never heard of the friendship from its siblings, and asks again; this
//! device answers with an ordinary acceptance of that request, which the existing outbox,
//! delivery retry and mailbox carry, and the requester commits as it commits any acceptance.
//! No request shows on either side, and nothing new goes on the wire.
//!
//! Driven by events only: an admitted request, a refreshed peer manifest, and the start of
//! the account network. Contention waits share the existing worker's finite deadline.
//! Work ends when the request is answered, is more than
//! [`RESYNC_WINDOW_MS`] old, or the friendship ended, was blocked, or this device was revoked.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use hub_core::account_view::AccountViewCheckpoint;
use hub_core::mailbox::request::RequestPlain;
use hub_core::{
    codec::decode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::FRIEND_DECISION_HISTORY_EVENTS,
    ids::{AccountId, FriendRequestId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipLaneEvents,
        RelationshipRequestWithdrawn, SignedRelationshipEvent,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    wire::{ContactState, RelationshipEventKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

mod backup;
mod history;
mod scan;
mod worker;
#[cfg(test)]
pub(crate) use backup::settle_restored_ignores;
pub(crate) use history::adopt_history;
use scan::{crossed_request, unanswered_request};
use worker::run_check;
type ResyncError = Box<dyn std::error::Error + Send + Sync>;

/// A request node changes its document revision without changing a lane head.
fn may_have_newer_request(revision: Option<u64>, seen: Option<u64>) -> bool {
    revision.is_some() && revision != seen
}

#[cfg(test)]
mod tests;

/// A request older than this is not answered: the requester has moved on (end state).
const RESYNC_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// At most [`PEER_ANSWERS`] re-sync acceptances per peer in this window, whatever it sends.
const PEER_WINDOW: Duration = Duration::from_secs(10 * 60);
const PEER_ANSWERS: u8 = 4;
/// How long a removed friend's older friendship waits before it is ended again after a failure.
const OUTLIVED_RETRY: Duration = Duration::from_secs(30);
/// Queued checks; a full queue drops the check, which the next start repeats.
const QUEUE: usize = 64;
/// Peers waiting for their manifest before their request can be checked. Bound class: in-memory
/// work list; a full list folds into one check of every friend instead of dropping a check
/// (never-brick R14).
///
/// bound: live -- an in-memory work list; a full list folds into one check of every friend (R14).
const MAX_AWAITING: usize = 256;
/// An armed end-of-window check that has not fired this long after its time is taken as lost
/// (its task went with a runtime), so the peer can be armed again (never-brick NET-8).
const LOST_REQUEUE_AFTER: Duration = Duration::from_secs(60);

enum Check {
    All(AccountId, Option<AccountId>),
    Peer(AccountId, AccountId),
    Backup {
        local: AccountId,
        after: Option<AccountId>,
        restart: bool,
    },
    /// One recovery-list friend; `restart` asks again even within the retry wait.
    BackupPeer {
        local: AccountId,
        peer: AccountId,
        restart: bool,
    },
    /// A device removal committed: its lane cutoffs go to the friends whose pair documents its
    /// commit wrote openings into (`crate::relationship_freeze_evidence`).
    RemovalCutoffs {
        local: AccountId,
        removal: hub_core::ids::GovernanceOpId,
        peers: Vec<AccountId>,
    },
}

#[derive(Default)]
pub(crate) struct FriendResyncState {
    queue: Mutex<Option<mpsc::Sender<Check>>>,
    worker: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
    seen_documents: Mutex<BTreeMap<(AccountId, AccountId), u64>>,
    awaiting_manifest: Mutex<BTreeSet<(AccountId, AccountId)>>,
    /// Checks that found the account view unreadable; the next settled publication of the
    /// account requeues them (`None`: every friend).
    awaiting_view: Mutex<BTreeSet<(AccountId, Option<AccountId>)>>,
    answered: Mutex<BTreeMap<(AccountId, AccountId), (Instant, u8)>>,
    /// Peers at their answer limit with a check armed for the end of their window, and when it
    /// fires.
    requeue_armed: Mutex<BTreeMap<(AccountId, AccountId), Instant>>,
}

impl HubApp {
    /// Starts this device's re-sync worker for `local` and checks every accepted friend once
    /// (requests stored before a crash or before an update). Replaces any previous worker.
    pub(crate) async fn start_friend_resync(
        self: &Arc<Self>,
        device: Arc<DeviceKeyBundle>,
        local: AccountId,
        endpoint: hub_net::IrohEndpoint,
    ) {
        let _ = self.stop_friend_resync().await;
        let (sender, mut receiver) = mpsc::channel(QUEUE);
        let _ = sender.try_send(Check::All(local, None));
        *self
            .friend_resync
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sender);
        let app = Arc::downgrade(self);
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        let worker = tokio::spawn(async move {
            let mut backup_tick = tokio::time::interval(Duration::from_secs(300));
            backup_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut first_backup_tick = true;
            loop {
                let check = tokio::select! {
                    biased;
                    () = stopped.cancelled() => break,
                    check = receiver.recv() => match check { Some(check) => check, None => break },
                    _ = backup_tick.tick() => {
                        let restart = std::mem::take(&mut first_backup_tick);
                        Check::Backup { local, after: None, restart }
                    },
                };
                let Some(strong) = Weak::upgrade(&app) else {
                    return;
                };
                let device = Arc::clone(&device);
                let endpoint = endpoint.clone();
                let cancel = stopped.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    run_check(&strong, &device, &endpoint, &cancel, check)
                })
                .await;
            }
        });
        *self
            .friend_resync
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((cancel, worker));
    }

    pub(crate) async fn stop_friend_resync(&self) -> Result<(), tokio::task::JoinError> {
        self.friend_resync
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let worker = self
            .friend_resync
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((cancel, worker)) = worker {
            cancel.cancel();
            // An admitted blocking check must release its store before shutdown returns.
            worker.await?;
        }
        Ok(())
    }

    /// Queues a check of `peer`'s requests; called after a friend request was admitted.
    pub(crate) fn schedule_friend_resync(&self, local: AccountId, peer: AccountId) {
        self.queue_friend_resync(Check::Peer(local, peer));
    }

    /// Queues sending the lane cutoffs of `removal`, a device removal of `local` just committed,
    /// to `peers`, the friends whose pair documents it wrote openings into. Without a running
    /// worker the removal's friends learn nothing from this device until it removes again.
    pub(crate) fn schedule_removal_cutoffs(
        &self,
        local: AccountId,
        removal: hub_core::ids::GovernanceOpId,
        peers: Vec<AccountId>,
    ) {
        self.queue_friend_resync(Check::RemovalCutoffs {
            local,
            removal,
            peers,
        });
    }

    /// Asks recovery-list friend `peer` for a re-sync now, even within its retry wait: a device
    /// removal waits for it ([`Self::resync_friends_before_removal`]).
    pub(crate) fn schedule_backup_friend_resync_now(&self, local: AccountId, peer: AccountId) {
        self.queue_friend_resync(Check::BackupPeer {
            local,
            peer,
            restart: true,
        });
    }

    pub(crate) fn schedule_backup_friend_resync(&self, local: AccountId, peer: Option<AccountId>) {
        self.queue_friend_resync(peer.map_or(
            Check::Backup {
                local,
                after: None,
                restart: false,
            },
            |peer| Check::BackupPeer {
                local,
                peer,
                restart: false,
            },
        ));
    }

    fn queue_friend_resync(&self, check: Check) {
        if let Some(queue) = self
            .friend_resync
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && queue.try_send(check).is_err()
        {
            tracing::debug!("friend re-sync: check queue full; the next start repeats it");
        }
    }

    /// A peer's account state changed (its manifest was refreshed, or a publication of the
    /// account settled): a request that waited for it is checked now, and so is every check
    /// that found the account's view unreadable.
    pub(crate) fn friend_resync_peer_changed(&self, local: AccountId, peer: AccountId) {
        if self
            .store()
            .pending_backup_friend(local, peer)
            .is_ok_and(|pending| pending.is_some())
        {
            self.schedule_backup_friend_resync(local, Some(peer));
        }
        let waited = self
            .friend_resync
            .awaiting_manifest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(local, peer));
        if waited {
            self.schedule_friend_resync(local, peer);
        }
        let parked = take_parked(&self.friend_resync, local);
        for (local, peer) in parked {
            self.queue_friend_resync(
                peer.map_or(Check::All(local, None), |peer| Check::Peer(local, peer)),
            );
        }
    }
}

/// Parks a check of `local` (`only`: one friend, `None`: every friend) until its view settles.
/// A full list folds `local`'s parked checks into one check of every friend: nothing is lost.
fn park_view(state: &FriendResyncState, local: AccountId, only: Option<AccountId>) {
    let mut awaiting = state
        .awaiting_view
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if awaiting.contains(&(local, None)) {
        return;
    }
    if awaiting.len() < MAX_AWAITING {
        awaiting.insert((local, only));
        return;
    }
    awaiting.retain(|(account, _)| *account != local);
    awaiting.insert((local, None));
}

/// Parks `peer`'s request until its manifest arrives; a full list parks a check of every friend
/// instead, so the request is still checked.
fn park_manifest(state: &FriendResyncState, local: AccountId, peer: AccountId) {
    let mut awaiting = state
        .awaiting_manifest
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if awaiting.len() < MAX_AWAITING || awaiting.contains(&(local, peer)) {
        awaiting.insert((local, peer));
        return;
    }
    drop(awaiting);
    park_view(state, local, None);
}

/// Takes the checks of `local` that wait for its view to settle.
fn take_parked(state: &FriendResyncState, local: AccountId) -> Vec<(AccountId, Option<AccountId>)> {
    let mut awaiting = state
        .awaiting_view
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let parked: Vec<_> = awaiting
        .iter()
        .filter(|(account, _)| *account == local)
        .copied()
        .collect();
    for check in &parked {
        awaiting.remove(check);
    }
    parked
}
