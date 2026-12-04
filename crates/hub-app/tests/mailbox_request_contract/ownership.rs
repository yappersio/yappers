//! Creator retry, cancellation and concurrent authoring keep one exact signed R.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used)]
use super::*;
use hub_app::{AcceptFriendRequestError, AuthoredFriendRequest};
use hub_crypto::{EntropyError, EntropySource};

struct RefuseEntropy;
impl EntropySource for RefuseEntropy {
    fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError::Unavailable)
    }
}

fn request(
    alice: &Account,
    bob: &Account,
    name: &str,
    now: u64,
    entropy: &mut impl EntropySource,
) -> Result<AuthoredFriendRequest, Box<AcceptFriendRequestError>> {
    alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.app.current_manifest_authority(alice.id).unwrap(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new(name.to_owned()).unwrap(),
            now,
            entropy,
        )
        .map_err(Box::new)
}

#[test]
fn retained_request_needs_no_entropy_and_cancellation_cannot_reopen_it() {
    let alice = Account::new(ALICE, 111);
    let bob = Account::new(BOB, 121);
    alice.knows(&bob);
    let first = request(&alice, &bob, "Alice", 1000, &mut Entropy(131)).unwrap();
    let retry = request(&alice, &bob, "Later caption", 2000, &mut RefuseEntropy).unwrap();
    assert_eq!(first.node, retry.node);
    assert_eq!(first.request_id, retry.request_id);
    assert_eq!(
        first.request.request.as_bytes(),
        retry.request.request.as_bytes()
    );
    assert!(first.intent == retry.intent);
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(alice.id, bob.id)
            .unwrap()
            .is_none()
    );
    let repo = alice.app.store().mailbox();
    repo.cancel_request_intent(alice.id, *first.request_id.as_bytes())
        .unwrap();
    assert!(
        request(&alice, &bob, "Alice", 2002, &mut RefuseEntropy).is_err_and(|error| {
            matches!(*error, AcceptFriendRequestError::MailboxRequest(error)
            if matches!(*error, hub_app::mailbox::requests::RequestAuthorError::Closed))
        })
    );
    let retained = repo
        .request_intent(alice.id, *first.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(retained.request.as_bytes(), first.intent.request.as_bytes());
    assert_eq!(retained.seed, first.intent.seed);
    assert_eq!(retained.not_after, first.intent.not_after);
    assert_eq!(
        retained.phase,
        hub_core::mailbox::storage_types::client_request::RequestIntentPhase::CANCELLED
    );
    assert_eq!(
        repo.request_outbox_page(alice.id, None, 64)
            .unwrap()
            .intents
            .len(),
        1
    );
    assert!(
        alice
            .app
            .store()
            .outbox()
            .pending_account_page(alice.id, None, 64)
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn concurrent_creators_share_one_request_intent_without_a_lane_or_packet() {
    let alice = Account::new(ALICE, 151);
    let bob = Account::new(BOB, 161);
    alice.knows(&bob);
    let ready = std::sync::Barrier::new(2);
    let call = |marker| {
        ready.wait();
        request(&alice, &bob, "Alice", 1000, &mut Entropy(marker)).unwrap()
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| call(171));
        let second = scope.spawn(|| call(181));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first.request_id, second.request_id);
    assert_eq!(first.node, second.node);
    assert!(first.intent == second.intent);
    let page = alice
        .app
        .store()
        .mailbox()
        .request_outbox_page(alice.id, None, 64)
        .unwrap();
    assert_eq!(page.intents.len(), 1);
    assert!(
        alice
            .app
            .store()
            .outbox()
            .pending_account_page(alice.id, None, 64)
            .unwrap()
            .0
            .is_empty()
    );
    let lane = hub_viewbase::RelationshipLaneSelector {
        event_account: alice.id,
        peer_account: bob.id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
    };
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_lane(alice.id, lane)
            .unwrap()
            .is_none()
    );
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
}
