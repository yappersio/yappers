//! Live policy gates exact signed R before latest-authority document admission.
#![deny(warnings)]
use hub_app::{FriendRequestIngress, FriendRequestSources};
use hub_core::{
    codec::CanonicalBytes,
    friend::{FriendDisplayName, FriendRequestBody},
    ids::AccountId,
    request_work::RequestWork,
};
use hub_crypto::{WorkEvaluator, WorkParams, friend_request_work_challenge, solve_work};
use hub_net::{AuthenticatedTransportPeer, FriendRequestService};
use std::sync::{Arc, atomic::AtomicBool};
#[path = "support/current_account.rs"]
mod current_account;
use current_account::Account;
use hub_store::mailbox::test_support::Entropy;

const ALICE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
const BITS: u8 = 3;
fn early() -> u64 {
    2_000
}
fn late() -> u64 {
    hub_app::FRIEND_REQUEST_WORK_RAISE_GRACE_MS + 2_000
}

fn accounts() -> (Account, Account, FriendRequestBody) {
    let sender = Account::new(ALICE, 31);
    let receiver = Account::new(BOB, 41);
    sender.knows(&receiver);
    let authored = sender
        .app
        .friend_authoring()
        .request(
            sender.device.as_ref(),
            sender.app.current_manifest_authority(sender.id).unwrap(),
            &sender.card,
            &receiver.card,
            FriendDisplayName::new("Policy".into()).unwrap(),
            1_000,
            &mut Entropy(51),
        )
        .unwrap();
    (sender, receiver, authored.request)
}
fn body(
    sender: &Account,
    original: &FriendRequestBody,
    marker: u8,
    work: Option<RequestWork>,
) -> FriendRequestBody {
    let mut plain = original.request.decode().unwrap();
    plain.request_id = [marker; 16];
    let mut result = original.clone();
    result.request =
        CanonicalBytes::from_value(&sender.device.sign_mailbox_request(plain).unwrap()).unwrap();
    result.ext.work = work;
    result
}
async fn stage(
    receiver: &Account,
    sender: &Account,
    body: FriendRequestBody,
    clock: fn() -> u64,
) -> bool {
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(
        &body.request.decode().unwrap(),
    )
    .unwrap();
    let before = receiver.state(sender.id);
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver.app),
        Arc::clone(&receiver.device),
        receiver.app.current_manifest_proof(receiver.id).unwrap(),
        clock,
    )
    .unwrap();
    ingress
        .stage_request(
            AuthenticatedTransportPeer::from_endpoint_id(sender.card.unsigned.iroh_endpoint_id),
            body,
        )
        .await
        .unwrap();
    assert_eq!(
        receiver.state(sender.id),
        before,
        "staging never changes consent or visible pending state"
    );
    receiver
        .app
        .store()
        .mailbox()
        .live_request_event(receiver.id, node)
        .unwrap()
        .is_some_and(|event| !event.handled)
}
/// When `accounts`' request was made; its marker-made copies keep it.
const CREATED_AT: u64 = 1_000;
/// The days a receiver lets a request made at [`CREATED_AT`] name (L-05): its own and the next
/// (none before day 0).
const DAYS: [u64; 2] = [CREATED_AT, CREATED_AT + 86_400_000];

/// Work for the request `request` (the marker [`body`] gives its id) from `sender`.
fn work(sender: AccountId, recipient: AccountId, request: u8, marker: u8) -> RequestWork {
    solve_work(
        WorkParams::STANDARD,
        &friend_request_work_challenge(sender, recipient, &[request; 16], CREATED_AT),
        BITS,
        &mut Entropy(marker),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn work_must_meet_the_current_level_and_bind_the_exact_recipient() {
    let (sender, receiver, original) = accounts();
    receiver.app.note_friend_request_work_published(BITS, 0);
    assert!(!stage(&receiver, &sender, body(&sender, &original, 61, None), late).await);
    let mut evaluator = WorkEvaluator::new(WorkParams::STANDARD).unwrap();
    let mut weak_for = |request: u8, work: &RequestWork| {
        DAYS.iter().all(|at| {
            let challenge =
                friend_request_work_challenge(sender.id, receiver.id, &[request; 16], *at);
            evaluator.work_bits(&challenge, work).unwrap() < u32::from(BITS)
        })
    };
    let weak = (0..=255)
        .map(|byte| RequestWork { nonce: [byte; 16] })
        .find(|work| weak_for(62, work))
        .unwrap();
    assert!(
        !stage(
            &receiver,
            &sender,
            body(&sender, &original, 62, Some(weak)),
            late
        )
        .await
    );
    let other = (1..=32)
        .map(|marker| work(sender.id, AccountId::from_bytes([0x5a; 32]), 63, marker))
        .find(|proof| weak_for(63, proof))
        .unwrap();
    assert!(
        !stage(
            &receiver,
            &sender,
            body(&sender, &original, 63, Some(other)),
            late
        )
        .await
    );
    // L-05: work done for another request of the same sender is refused.
    let another_request = (1..=32)
        .map(|marker| work(sender.id, receiver.id, 70, marker))
        .find(|proof| weak_for(64, proof))
        .unwrap();
    assert!(
        !stage(
            &receiver,
            &sender,
            body(&sender, &original, 64, Some(another_request)),
            late
        )
        .await
    );
    assert!(
        stage(
            &receiver,
            &sender,
            body(
                &sender,
                &original,
                64,
                Some(work(sender.id, receiver.id, 64, 9))
            ),
            late
        )
        .await
    );
}

#[tokio::test]
async fn a_raised_level_applies_after_its_grace() {
    let (sender, receiver, original) = accounts();
    receiver
        .app
        .note_friend_request_work_published(BITS, early());
    assert!(
        stage(
            &receiver,
            &sender,
            body(&sender, &original, 65, None),
            early
        )
        .await
    );
    assert!(!stage(&receiver, &sender, body(&sender, &original, 66, None), late).await);
}

#[tokio::test]
async fn spaces_only_refuses_a_stranger_and_code_enabled_admits_it() {
    let (sender, receiver, original) = accounts();
    receiver
        .app
        .set_friend_request_sources(FriendRequestSources {
            with_code: false,
            from_spaces: true,
        })
        .unwrap();
    assert!(
        !stage(
            &receiver,
            &sender,
            body(&sender, &original, 67, None),
            early
        )
        .await
    );
    receiver
        .app
        .set_friend_request_sources(FriendRequestSources::default())
        .unwrap();
    assert!(
        stage(
            &receiver,
            &sender,
            body(&sender, &original, 68, None),
            early
        )
        .await
    );
}

#[tokio::test]
async fn code_only_keeps_a_stranger_request_without_claiming_acceptance() {
    let (sender, receiver, original) = accounts();
    receiver
        .app
        .set_friend_request_sources(FriendRequestSources {
            with_code: true,
            from_spaces: false,
        })
        .unwrap();
    assert!(
        stage(
            &receiver,
            &sender,
            body(&sender, &original, 69, None),
            early
        )
        .await
    );
}

#[tokio::test]
async fn fresh_outer_work_can_resume_the_same_policy_rejected_signed_request() {
    let (sender, receiver, original) = accounts();
    receiver.app.note_friend_request_work_published(BITS, 0);
    let plain = body(&sender, &original, 77, None);
    let proven = body(
        &sender,
        &original,
        77,
        Some(work(sender.id, receiver.id, 77, 78)),
    );
    assert_eq!(plain.request.as_bytes(), proven.request.as_bytes());
    assert!(!stage(&receiver, &sender, plain, late).await);
    assert!(stage(&receiver, &sender, proven, late).await);
    assert_eq!(receiver.state(sender.id), None);
}
