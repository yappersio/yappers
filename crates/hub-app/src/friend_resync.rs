//! Test round 2026-10-15 #32: a friend request from an account this one already holds as an
//! accepted friend is a re-sync, not a new friendship. A device of that account was restored
//! from its words, or never heard of the friendship from its siblings, and asks again; this
//! device answers with an ordinary acceptance of that request, which the existing outbox,
//! delivery retry and mailbox carry, and the requester commits as it commits any acceptance.
//! No request shows on either side, and nothing new goes on the wire.
//!
//! Driven by events only: an admitted request, a refreshed peer manifest, and the start of
//! the account network. No timer. Work ends when the request is answered, is more than
//! [`RESYNC_WINDOW_MS`] old, or the friendship ended, was blocked, or this device was revoked.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    codec::decode_canonical_body,
    document::RelationshipDocumentIdBody,
    ids::{AccountId, FriendRequestId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipContactRequested,
        RelationshipRequestWithdrawn, SignedRelationshipEvent,
    },
    relationship_publication::RelationshipDocumentRecordKind,
    wire::{ContactState, RelationshipEventKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use tokio::{sync::mpsc, time::Instant};

use crate::HubApp;

/// A request older than this is not answered: the requester has moved on (end state).
const RESYNC_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// At most [`PEER_ANSWERS`] re-sync acceptances per peer in this window, whatever it sends.
const PEER_WINDOW: Duration = Duration::from_secs(10 * 60);
const PEER_ANSWERS: u8 = 4;
/// Queued checks; a full queue drops the check, which the next start repeats.
const QUEUE: usize = 64;
/// Peers waiting for their manifest before their request can be checked.
const MAX_AWAITING: usize = 256;

enum Check {
    All(AccountId),
    Peer(AccountId, AccountId),
}

#[derive(Default)]
pub(crate) struct FriendResyncState {
    queue: Mutex<Option<mpsc::Sender<Check>>>,
    awaiting_manifest: Mutex<BTreeSet<(AccountId, AccountId)>>,
    answered: Mutex<BTreeMap<(AccountId, AccountId), (Instant, u8)>>,
}

impl HubApp {
    /// Starts this device's re-sync worker for `local` and checks every accepted friend once
    /// (requests stored before a crash or before an update). Replaces any previous worker.
    pub(crate) fn start_friend_resync(
        self: &Arc<Self>,
        device: Arc<DeviceKeyBundle>,
        local: AccountId,
    ) {
        let (sender, mut receiver) = mpsc::channel(QUEUE);
        let _ = sender.try_send(Check::All(local));
        *self
            .friend_resync
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sender);
        let app = Arc::downgrade(self);
        tokio::spawn(async move {
            // Ends when a newer worker replaced the sender or the app is gone.
            while let Some(check) = receiver.recv().await {
                let Some(strong) = Weak::upgrade(&app) else {
                    return;
                };
                let device = Arc::clone(&device);
                let _ =
                    tokio::task::spawn_blocking(move || run_check(&strong, &device, check)).await;
            }
        });
    }

    /// Queues a check of `peer`'s requests; called after a friend request was admitted.
    pub(crate) fn schedule_friend_resync(&self, local: AccountId, peer: AccountId) {
        if let Some(queue) = self
            .friend_resync
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && queue.try_send(Check::Peer(local, peer)).is_err()
        {
            tracing::debug!("friend re-sync: check queue full; the next start repeats it");
        }
    }

    /// A peer's account state changed (its manifest was refreshed): a request that waited for
    /// it is checked now.
    pub(crate) fn friend_resync_peer_changed(&self, local: AccountId, peer: AccountId) {
        let waited = self
            .friend_resync
            .awaiting_manifest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(local, peer));
        if waited {
            self.schedule_friend_resync(local, peer);
        }
    }
}

fn run_check(app: &HubApp, device: &DeviceKeyBundle, check: Check) {
    let (local, peers) = match check {
        Check::Peer(local, peer) => (local, vec![peer]),
        Check::All(local) => {
            let peers = app
                .store()
                .account_views()
                .load_current_checkpoint(local)
                .ok()
                .flatten()
                .map(|checkpoint| {
                    checkpoint
                        .snapshot
                        .id_body
                        .contacts
                        .as_slice()
                        .iter()
                        .filter(|contact| contact.state == ContactState::ACCEPTED)
                        .map(|contact| contact.peer_account)
                        .collect()
                })
                .unwrap_or_default();
            (local, peers)
        }
    };
    for peer in peers {
        if let Err(error) = answer_peer(app, device, local, peer) {
            tracing::warn!(%error, "friend re-sync: an accepted friend's request stays unanswered");
        }
    }
}

type ResyncError = Box<dyn std::error::Error + Send + Sync>;

fn answer_peer(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ResyncError> {
    let Some((request_id, requested)) = unanswered_request(app, local, peer)? else {
        tracing::debug!("friend re-sync: no unanswered request of an accepted friend");
        return Ok(());
    };
    // Only a request signed by a device the friend's current manifest names; else the
    // manifest is refreshed by the existing path and the request checked when it lands.
    let author = &requested.unsigned.id_body;
    let current = app.store().hub_cards().current(peer)?.is_some_and(|route| {
        route
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == author.author_device_id
                    && entry.device_generation == author.author_device_generation
            })
    });
    if !current {
        tracing::debug!("friend re-sync: the request's device waits for the friend's manifest");
        let mut awaiting = app
            .friend_resync
            .awaiting_manifest
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if awaiting.len() < MAX_AWAITING {
            awaiting.insert((local, peer));
        }
        drop(awaiting);
        app.notify_network_route_peer_changed(local, peer);
        return Ok(());
    }
    {
        let now = Instant::now();
        let mut answered = app
            .friend_resync
            .answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        answered.retain(|_, (since, _)| now.saturating_duration_since(*since) < PEER_WINDOW);
        let (_, count) = answered.entry((local, peer)).or_insert((now, 0));
        if *count >= PEER_ANSWERS {
            tracing::debug!("friend re-sync: this friend's answers wait for the next window");
            return Ok(());
        }
        *count += 1;
    }
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let card = app
        .prepared_local_hub_card(now_ms)?
        .ok_or("the local hub card is unavailable")?;
    let authority = app.current_manifest_authority(local)?;
    app.friend_authoring().accept_resync(
        device,
        authority,
        card.card(),
        peer,
        request_id,
        requested,
        now_ms,
        &mut hub_crypto::OsEntropy,
    )?;
    tracing::info!("friend re-sync: answered an accepted friend's new request");
    app.signal_delivery_retry(local, peer);
    Ok(())
}

/// The newest request `peer` sent this account, recent, that nothing answered yet, while the
/// contact is accepted (not blocked, not removed) and its accepted request is another one.
fn unanswered_request(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<(FriendRequestId, SignedRelationshipEvent)>, ResyncError> {
    let Some(checkpoint) = app.store().account_views().load_current_checkpoint(local)? else {
        return Ok(None);
    };
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    let Some(contact) = contacts
        .binary_search_by_key(&peer, |contact| contact.peer_account)
        .ok()
        .map(|index| &contacts[index])
        .filter(|contact| contact.state == ContactState::ACCEPTED)
    else {
        return Ok(None);
    };
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    };
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let Some(snapshot) = app.store().documents().get_relationship(&descriptor)? else {
        return Ok(None);
    };
    let mut document = hub_viewbase::RelationshipDocument::load(body, &snapshot.bytes)?;
    let mut requests = Vec::new();
    let mut answered = BTreeSet::new();
    for record in document.records()? {
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        let event_body = &event.unsigned.id_body;
        if event_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED {
            let requested = decode_canonical_body::<RelationshipContactRequested>(
                event_body.event_body.as_slice(),
            )?;
            if event_body.account_id == peer && requested.peer_account == local {
                requests.push((requested.request_id, event));
            }
        } else {
            answered.insert(request_id_of(event_body)?);
        }
    }
    let cutoff = hub_core::time::unix_now_ms_saturating().saturating_sub(RESYNC_WINDOW_MS);
    Ok(requests
        .into_iter()
        .filter(|(request_id, event)| {
            Some(*request_id) != contact.request_id
                && !answered.contains(request_id)
                && event.unsigned.id_body.created_at_ms >= cutoff
        })
        .max_by_key(|(_, event)| event.unsigned.id_body.created_at_ms))
}

/// The request an acceptance, withdrawal or removal answers.
fn request_id_of(
    body: &hub_core::relationship::RelationshipEventIdBody,
) -> Result<FriendRequestId, ResyncError> {
    let bytes = body.event_body.as_slice();
    Ok(match body.event_kind {
        RelationshipEventKind::CONTACT_ACCEPTED => {
            decode_canonical_body::<RelationshipContactAccepted>(bytes)?.request_id
        }
        RelationshipEventKind::REQUEST_WITHDRAWN => {
            decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)?.request_id
        }
        _ => decode_canonical_body::<RelationshipContactRemoved>(bytes)?.request_id,
    })
}
