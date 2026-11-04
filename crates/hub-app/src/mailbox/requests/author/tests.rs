//! Actual R authoring freezes node/copies once and refuses cross-peer identity reuse.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::codec::CanonicalBytes;
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};

pub(in crate::mailbox::requests) fn fixture() -> Fixture {
    let f = Fixture::with_accounts(11, 22, false);
    let own = owner_image(&f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), own, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let other = Fixture::with_accounts(22, 11, false);
    let peer = owner_image(&other, 1, 1, 1);
    let discovery = FriendDiscovery {
        account_id: f.peer.account(),
        name: hub_core::bounded::BoundedBytes::new(b"Peer".to_vec()).unwrap(),
        ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(hub_core::mailbox::request::MailboxDiscovery {
                bootstrap: peer.root_bootstrap,
                authority: peer.own_authority,
                ext: Default::default(),
            }),
            ..Default::default()
        },
    };
    f.store
        .mailbox()
        .cache_request_discovery(
            f.local.account(),
            &CanonicalBytes::from_value(&discovery).unwrap(),
            |_| Some(owner_service().public_key()),
        )
        .unwrap();
    f
}

pub(in crate::mailbox::requests) fn input(f: &Fixture) -> RequestAuthorInput<'static> {
    RequestAuthorInput {
        direct_card: None,
        account: f.local.account(),
        draft: RequestDraft {
            request_id: [225; 16],
            recipient: f.peer.account(),
            name: "Local",
            greeting: "Hello",
            created_at: 1000,
        },
        work: None,
        growth: None,
        now_ms: 1100,
    }
}

#[test]
fn a_new_request_freezes_exact_r_document_and_copies_before_any_transport() {
    let f = fixture();
    let authored = author_request(
        &f.store,
        &f.local.device,
        input(&f),
        |_| Some(owner_service().public_key()),
        &mut Entropy(226),
    )
    .unwrap();
    assert!(authored.body.request == authored.intent.request);
    assert_eq!(authored.intent.destinations.len(), 2);
    assert!(
        f.store
            .relationships()
            .requested_node(f.local.account(), f.peer.account(), authored.node)
            .unwrap()
            .unwrap()
            == authored.body.request
    );
    assert!(
        !f.store
            .account_views()
            .accepted_contact_since_published(f.local.account(), f.peer.account())
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn creator_retry_keeps_original_name_greeting_timestamp_seed_and_destinations() {
    let f = fixture();
    let first = author_request(
        &f.store,
        &f.local.device,
        input(&f),
        |_| Some(owner_service().public_key()),
        &mut Entropy(227),
    )
    .unwrap();
    let mut retry = input(&f);
    retry.draft.name = "Changed";
    retry.draft.greeting = "Changed greeting";
    retry.draft.created_at = 2000;
    let next = author_request(
        &f.store,
        &f.local.device,
        retry,
        |_| Some(owner_service().public_key()),
        &mut Entropy(228),
    )
    .unwrap();
    assert_eq!(next.node, first.node);
    assert!(next.intent == first.intent);
    assert!(next.body.request == first.body.request);
}

#[test]
fn cross_peer_identity_reuse_and_wrong_local_device_cannot_author_another_intent() {
    let f = fixture();
    author_request(
        &f.store,
        &f.local.device,
        input(&f),
        |_| Some(owner_service().public_key()),
        &mut Entropy(229),
    )
    .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let mut wrong = input(&f);
    wrong.draft.recipient = hub_core::ids::AccountId::from_bytes([230; 32]);
    assert!(
        author_request(
            &f.store,
            &f.local.device,
            wrong,
            |_| Some(owner_service().public_key()),
            &mut Entropy(231)
        )
        .is_err()
    );
    assert!(
        author_request(
            &f.store,
            &f.sibling,
            input(&f),
            |_| Some(owner_service().public_key()),
            &mut Entropy(232)
        )
        .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn expired_or_cancelled_creator_intents_cannot_restart_live_or_mailbox_delivery() {
    for expired in [false, true] {
        let f = fixture();
        let first = author_request(
            &f.store,
            &f.local.device,
            input(&f),
            |_| Some(owner_service().public_key()),
            &mut Entropy(233),
        )
        .unwrap();
        let mut retry = input(&f);
        if expired {
            retry.now_ms = first.intent.not_after;
        } else {
            f.store
                .mailbox()
                .cancel_request_intent(f.local.account(), first.intent.request_id)
                .unwrap();
        }
        let before = f.store.persisted_rows_fingerprint().unwrap();
        assert!(matches!(
            author_request(
                &f.store,
                &f.local.device,
                retry,
                |_| Some(owner_service().public_key()),
                &mut Entropy(234)
            ),
            Err(RequestAuthorError::Closed)
        ));
        assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    }
}
