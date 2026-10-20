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
    account_view::AccountViewCheckpoint,
    view::{ContactView, TrustedRelationshipLaneHead},
};
use hub_core::{
    codec::decode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::FRIEND_DECISION_HISTORY_EVENTS,
    ids::{AccountId, FriendRequestId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipContactRequested,
        RelationshipLaneEvents, RelationshipRequestWithdrawn, SignedRelationshipEvent,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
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
    /// Checks that found the account view unreadable; the next settled publication of the
    /// account requeues them (`None`: every friend).
    awaiting_view: Mutex<BTreeSet<(AccountId, Option<AccountId>)>>,
    answered: Mutex<BTreeMap<(AccountId, AccountId), (Instant, u8)>>,
    /// Peers at their answer limit with a check armed for the end of their window.
    requeue_armed: Mutex<BTreeSet<(AccountId, AccountId)>>,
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
        self.queue_friend_resync(Check::Peer(local, peer));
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
                peer.map_or(Check::All(local), |peer| Check::Peer(local, peer)),
            );
        }
    }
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

fn run_check(app: &Arc<HubApp>, device: &DeviceKeyBundle, check: Check) {
    let (local, only) = match check {
        Check::Peer(local, peer) => (local, Some(peer)),
        Check::All(local) => (local, None),
    };
    let view = match app.friend_view(local, crate::SettleWait::Wait) {
        Ok((view, _)) => view,
        Err(error) => {
            tracing::warn!(%error, "friend re-sync: the account view is unreadable; checked again once it settles");
            let mut awaiting = app
                .friend_resync
                .awaiting_view
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if awaiting.len() < MAX_AWAITING {
                awaiting.insert((local, only));
            }
            return;
        }
    };
    let checkpoint = view.checkpoint();
    let peers = match only {
        Some(peer) => vec![peer],
        None => checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| {
                contact.state == ContactState::ACCEPTED
                    && may_have_newer_request(
                        checkpoint.snapshot.id_body.relationship_heads.as_slice(),
                        local,
                        contact,
                    )
            })
            .map(|contact| contact.peer_account)
            .collect(),
    };
    for peer in peers {
        if let Err(error) = answer_peer(app, device, checkpoint, local, peer) {
            tracing::warn!(%error, "friend re-sync: an accepted friend's request stays unanswered");
        }
    }
}

/// Whether the friend's lanes toward this account head with anything but the friendship's own
/// request or acceptance: only then can a newer request stand, so only then is its document read.
fn may_have_newer_request(
    heads: &[TrustedRelationshipLaneHead],
    local: AccountId,
    contact: &ContactView,
) -> bool {
    let own = [contact.requested.as_ref(), contact.accepted.as_ref()];
    heads
        .iter()
        .filter(|head| head.event_account == contact.peer_account && head.peer_account == local)
        .any(|head| {
            !own.iter()
                .flatten()
                .any(|event| event.event_id == head.event_id)
        })
}

type ResyncError = Box<dyn std::error::Error + Send + Sync>;

fn answer_peer(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ResyncError> {
    let Some((request_id, requested, history)) = unanswered_request(app, checkpoint, local, peer)?
    else {
        tracing::debug!("friend re-sync: no unanswered request of an accepted friend");
        return Ok(());
    };
    // An accepted friend asking again most likely restored from its words: if this device
    // holds its backup, look its restore locator up now, past the usual wait.
    app.signal_friend_recovery_probe_now(local, peer);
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
    if let Some(window_end) = answers_exhausted(&app.friend_resync, local, peer, Instant::now()) {
        tracing::debug!("friend re-sync: this friend's answers wait for the next window");
        requeue_at(app, local, peer, window_end);
        return Ok(());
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
        history,
        now_ms,
        &mut hub_crypto::OsEntropy,
    )?;
    // Only an answer made counts against the friend's window.
    count_answer(&app.friend_resync, local, peer, Instant::now());
    tracing::info!("friend re-sync: answered an accepted friend's new request");
    app.signal_delivery_retry(local, peer);
    Ok(())
}

/// When `peer` has used its answers in the window as of `now`: the window's end.
fn answers_exhausted(
    state: &FriendResyncState,
    local: AccountId,
    peer: AccountId,
    now: Instant,
) -> Option<Instant> {
    let mut answered = state
        .answered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    answered.retain(|_, (since, _)| now.saturating_duration_since(*since) < PEER_WINDOW);
    answered
        .get(&(local, peer))
        .filter(|(_, count)| *count >= PEER_ANSWERS)
        .map(|(since, _)| *since + PEER_WINDOW)
}

fn count_answer(state: &FriendResyncState, local: AccountId, peer: AccountId, now: Instant) {
    let mut answered = state
        .answered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    answered.entry((local, peer)).or_insert((now, 0)).1 += 1;
}

/// Checks `peer` again at `at`, the end of its window; at most one such check is armed per peer.
fn requeue_at(app: &Arc<HubApp>, local: AccountId, peer: AccountId, at: Instant) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !app
        .friend_resync
        .requeue_armed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((local, peer))
    {
        return;
    }
    let app = Arc::downgrade(app);
    runtime.spawn(async move {
        tokio::time::sleep_until(at).await;
        if let Some(app) = app.upgrade() {
            app.friend_resync
                .requeue_armed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(local, peer));
            app.schedule_friend_resync(local, peer);
        }
    });
}

/// The newest request `peer` sent this account, recent, that nothing answered yet, while the
/// contact is accepted (not blocked, not removed) and its accepted request is another one;
/// with the peer account's own older events this document holds, which a restored device of
/// it may lack (none past [`FRIEND_DECISION_HISTORY_EVENTS`]: its siblings or backup bring them).
#[allow(clippy::type_complexity)]
fn unanswered_request(
    app: &HubApp,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<
    Option<(
        FriendRequestId,
        SignedRelationshipEvent,
        Option<RelationshipLaneEvents>,
    )>,
    ResyncError,
> {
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
    let mut own_events = Vec::new();
    for record in document.records()? {
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        let event_body = &event.unsigned.id_body;
        if event_body.account_id == peer {
            own_events.push(event.clone());
        }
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
    let Some((request_id, requested)) = newest_unanswered(
        requests,
        &answered,
        contact.request_id,
        hub_core::time::unix_now_ms_saturating(),
    ) else {
        return Ok(None);
    };
    own_events.retain(|event| event.unsigned.event_id != requested.unsigned.event_id);
    let history = (!own_events.is_empty() && own_events.len() <= FRIEND_DECISION_HISTORY_EVENTS)
        .then(|| RelationshipLaneEvents::new(own_events))
        .transpose()?;
    Ok(Some((request_id, requested, history)))
}

/// The newest of `requests` that is not the contact's accepted one, not answered, and not
/// older than [`RESYNC_WINDOW_MS`] at `now_ms`.
fn newest_unanswered(
    requests: Vec<(FriendRequestId, SignedRelationshipEvent)>,
    answered: &BTreeSet<FriendRequestId>,
    accepted: Option<FriendRequestId>,
    now_ms: u64,
) -> Option<(FriendRequestId, SignedRelationshipEvent)> {
    let cutoff = now_ms.saturating_sub(RESYNC_WINDOW_MS);
    requests
        .into_iter()
        .filter(|(request_id, event)| {
            Some(*request_id) != accepted
                && !answered.contains(request_id)
                && event.unsigned.id_body.created_at_ms >= cutoff
        })
        .max_by_key(|(_, event)| event.unsigned.id_body.created_at_ms)
}

/// Test round #32: a re-sync acceptance's copy of this account's own older events for the
/// friendship with `peer`. They must all be this account's, toward `peer`; they are verified
/// against this account's governance as a sibling's are, and committed through the same
/// relationship document path. Any foreign or invalid event ignores the whole copy (the
/// acceptance itself already applied).
pub(crate) fn adopt_history(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    history: &RelationshipLaneEvents,
) -> Result<(), ResyncError> {
    let mut records = Vec::with_capacity(history.len());
    for event in history.as_slice() {
        let body = &event.unsigned.id_body;
        if body.account_id != local || body.peer_account != peer {
            return Err("a re-sync history event is not this account's own".into());
        }
        records.push(RelationshipDocumentRecord::relationship_event(event)?);
    }
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    };
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let store = app.store();
    let snapshot = store
        .documents()
        .get_relationship(&descriptor)?
        .ok_or("the friendship's document is not here yet")?;
    let mut candidate = hub_viewbase::RelationshipDocument::load(body.clone(), &snapshot.bytes)?;
    let before = candidate.records()?.len();
    candidate.apply_records(&records)?;
    let records = candidate.records()?;
    if records.len() == before {
        return Ok(());
    }
    let authority =
        hub_store::PeerCommitAuthority::new(store.governance().persisted_frontier_token(local)?)?;
    let usage = store.relationships().prepare_sync_usage_guard(local)?;
    let evidence = store
        .account_views()
        .load_relationship_sync_candidate(local, peer)?;
    let reductions = crate::account_view_publication::validate_synced_relationship_records(
        local, &body, &records, &evidence,
    )?;
    let peer_frontier = evidence
        .peer_governance()
        .iter()
        .find(|state| state.peer_account == peer)
        .and_then(|state| state.frontier.as_ref());
    let reservation = evidence
        .reservations()
        .iter()
        .find(|reservation| reservation.document_id == descriptor.document_id);
    let growth_view =
        crate::account_view_publication::prepare_growth_account_view(store, local, Some(peer))?;
    let growth = store.relationships().prepare_growth_admission(
        &growth_view.evidence,
        &growth_view.checkpoint,
        peer,
    )?;
    store.relationships().commit_adopted_history(
        &descriptor,
        Some(snapshot.revision),
        &authority,
        peer_frontier,
        evidence.quarantine_frontier(),
        reservation,
        &usage,
        &mut candidate,
        &reductions,
        &growth,
    )?;
    app.account_view_after_write(local)?;
    app.notify_peer_account_state_changed(local, peer);
    tracing::info!("friend re-sync: adopted this account's older events from the friend");
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedString},
        codec::encode_canonical_body,
        ids::ManifestId,
        relationship::{
            RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
            derive_relationship_event_id,
        },
    };

    fn request(
        from: AccountId,
        to: AccountId,
        marker: u8,
        created_at_ms: u64,
    ) -> SignedRelationshipEvent {
        let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        let requested = RelationshipContactRequested {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: to,
            display_name: BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: from,
            peer_account: to,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([3; 32]),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms,
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
        };
        device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    #[test]
    fn a_request_older_than_the_window_is_not_answered() {
        let (peer, local) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let now = RESYNC_WINDOW_MS + 10_000;
        let old = (
            FriendRequestId::from_bytes([7; 16]),
            request(peer, local, 7, 9_999),
        );
        let fresh = (
            FriendRequestId::from_bytes([8; 16]),
            request(peer, local, 8, 10_000),
        );
        let answered = BTreeSet::new();
        assert!(newest_unanswered(vec![old.clone()], &answered, None, now).is_none());
        let picked = newest_unanswered(vec![old, fresh.clone()], &answered, None, now).unwrap();
        assert_eq!(picked.0, fresh.0);
        // The contact's own accepted request and an answered one are never picked.
        assert!(newest_unanswered(vec![fresh.clone()], &answered, Some(fresh.0), now).is_none());
        let answered = BTreeSet::from([fresh.0]);
        assert!(newest_unanswered(vec![fresh], &answered, None, now).is_none());
    }

    #[test]
    fn a_history_copy_with_a_foreign_event_is_ignored_whole() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let stranger = AccountId::from_bytes([9; 32]);
        let history = RelationshipLaneEvents::new(vec![
            request(local, peer, 1, 1),
            request(stranger, peer, 2, 2),
        ])
        .unwrap();
        let error = adopt_history(&app, local, peer, &history).unwrap_err();
        assert!(error.to_string().contains("not this account's own"));
    }

    fn provenance(event: u8, account: AccountId) -> hub_core::view::RelationshipEventProvenance {
        hub_core::view::RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: hub_core::ids::RelationshipEventId::from_bytes([event; 32]),
            event_account: account,
            author_manifest_id: ManifestId::from_bytes([3; 32]),
            governance_heads: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            freeze_governance_ids: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
        }
    }

    fn head(from: AccountId, to: AccountId, event: u8) -> TrustedRelationshipLaneHead {
        TrustedRelationshipLaneHead {
            version: WireVersion::new(),
            event_account: from,
            peer_account: to,
            device_id: hub_core::ids::DeviceId::from_bytes([4; 32]),
            device_generation: 1,
            lane_seq: 1,
            event_id: hub_core::ids::RelationshipEventId::from_bytes([event; 32]),
        }
    }

    /// P2 #16: a start reads the document only of a friend whose lanes toward this account
    /// head with something newer than the friendship's own request and acceptance.
    #[test]
    fn only_a_friend_with_a_newer_event_is_read_at_start() {
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let contact = ContactView {
            version: WireVersion::new(),
            peer_account: peer,
            state: ContactState::ACCEPTED,
            request_id: Some(FriendRequestId::from_bytes([9; 16])),
            requested: Some(provenance(10, peer)),
            accepted: Some(provenance(11, local)),
            private_policy_operation_id: None,
        };
        // Its own request heads its lane; this account's lanes do not count.
        let settled = [head(peer, local, 10), head(local, peer, 12)];
        assert!(!may_have_newer_request(&settled, local, &contact));
        let asked_again = [head(peer, local, 10), head(peer, local, 13)];
        assert!(may_have_newer_request(&asked_again, local, &contact));
    }

    /// P2 #17: only answers made count, and a friend at its limit is told when its window ends.
    #[test]
    fn the_answer_limit_counts_answers_made_and_ends_with_its_window() {
        let state = FriendResyncState::default();
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let start = Instant::now();
        for _ in 0..PEER_ANSWERS {
            assert_eq!(answers_exhausted(&state, local, peer, start), None);
            count_answer(&state, local, peer, start);
        }
        assert_eq!(
            answers_exhausted(&state, local, peer, start),
            Some(start + PEER_WINDOW)
        );
        assert_eq!(
            answers_exhausted(&state, local, peer, start + PEER_WINDOW),
            None
        );
    }

    /// P2 #4: a check that found the view unreadable is taken back once that account settles,
    /// and only that account's.
    #[test]
    fn parked_checks_are_taken_for_their_account_only() {
        let state = FriendResyncState::default();
        let (local, other, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
        );
        state.awaiting_view.lock().unwrap().extend([
            (local, None),
            (local, Some(peer)),
            (other, None),
        ]);
        assert_eq!(
            take_parked(&state, local),
            vec![(local, None), (local, Some(peer))]
        );
        assert!(take_parked(&state, local).is_empty());
        assert_eq!(take_parked(&state, other), vec![(other, None)]);
    }
}
