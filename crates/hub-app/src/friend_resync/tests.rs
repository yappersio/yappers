//! Re-sync selection, foreign history refusal and bounded event-driven scheduling.
#![allow(clippy::unwrap_used)]
use super::scan::newest_unanswered;
use super::worker::{answers_exhausted, count_answer};
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    ids::ManifestId,
    relationship::{
        RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
        derive_relationship_event_id,
    },
};

mod crossed;

fn lane_event(
    from: AccountId,
    to: AccountId,
    marker: u8,
    created_at_ms: u64,
) -> SignedRelationshipEvent {
    let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let requested = RelationshipContactAccepted {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([marker; 16]),
        peer_account: to,
        requested_event_id: hub_core::ids::RelationshipEventId::from_bytes([marker; 32]),
    };
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: from,
        peer_account: to,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![requested.requested_event_id]).unwrap(),
        created_at_ms,
        event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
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
    let now = RESYNC_WINDOW_MS + 10_000;
    let old = (FriendRequestId::from_bytes([7; 16]), request(7, 9_999));
    let fresh = (FriendRequestId::from_bytes([8; 16]), request(8, 10_000));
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
        lane_event(local, peer, 1, 1),
        lane_event(stranger, peer, 2, 2),
    ])
    .unwrap();
    let error = adopt_history(&app, local, peer, &history).unwrap_err();
    assert!(error.to_string().contains("not this account's own"));
}

/// A request node has no lane slot: unchanged document revisions are skipped.
#[test]
fn only_a_friend_with_a_newer_event_is_read_at_start() {
    assert!(!may_have_newer_request(None, None));
    assert!(may_have_newer_request(Some(10), None));
    assert!(!may_have_newer_request(Some(10), Some(10)));
    assert!(may_have_newer_request(Some(11), Some(10)));
    assert!(may_have_newer_request(Some(9), Some(10)));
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
    state
        .awaiting_view
        .lock()
        .unwrap()
        .extend([(local, None), (local, Some(peer)), (other, None)]);
    assert_eq!(
        take_parked(&state, local),
        vec![(local, None), (local, Some(peer))]
    );
    assert!(take_parked(&state, local).is_empty());
    assert_eq!(take_parked(&state, other), vec![(other, None)]);
}
/// R14 (never-brick): a full parking list never drops a check: it folds into one check of
/// every friend of that account.
#[test]
fn a_full_parking_list_folds_into_a_check_of_every_friend() {
    let state = FriendResyncState::default();
    let local = AccountId::from_bytes([1; 32]);
    let peer = |index: usize| {
        let mut bytes = [9; 32];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        AccountId::from_bytes(bytes)
    };
    for index in 0..MAX_AWAITING {
        park_manifest(&state, local, peer(index));
    }
    park_manifest(&state, local, peer(MAX_AWAITING));
    assert_eq!(take_parked(&state, local), vec![(local, None)]);
    for index in 0..MAX_AWAITING {
        park_view(&state, local, Some(peer(index)));
    }
    park_view(&state, local, Some(peer(MAX_AWAITING)));
    assert_eq!(take_parked(&state, local), vec![(local, None)]);
}

/// NET-8 (never-brick): an armed end-of-window check whose task never fired does not keep the
/// peer from being armed again.
#[test]
fn a_lost_requeue_can_be_armed_again() {
    let state = FriendResyncState::default();
    let (local, peer) = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let now = Instant::now();
    let at = now + PEER_WINDOW;
    assert!(worker::arm_requeue(&state, local, peer, at, now));
    assert!(!worker::arm_requeue(
        &state,
        local,
        peer,
        at,
        now + PEER_WINDOW
    ));
    assert!(worker::arm_requeue(
        &state,
        local,
        peer,
        at + PEER_WINDOW,
        at + LOST_REQUEUE_AFTER
    ));
}

fn request(marker: u8, created_at: u64) -> RequestPlain {
    use crate::mailbox::tickets::{RequestDraft, compose_request, prepare_reply_grants};
    use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};
    let f = Fixture::with_accounts(11, 22, false);
    let image = owner_image(&f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    prepare_reply_grants(
        true,
        &f.store,
        f.local.account(),
        f.peer.account(),
        &f.local.device,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    compose_request(
        &f.store,
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        RequestDraft {
            request_id: [marker; 16],
            recipient: f.peer.account(),
            name: "Peer",
            greeting: "Hello",
            created_at,
        },
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
}
