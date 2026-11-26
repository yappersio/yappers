//! Existing conversation views and attachment cleanup observe only committed mailbox effects.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::fetch::{
    FetchCoordinator,
    tests::production::{install, message_copies},
};
use hub_core::{
    codec::encode_canonical_body,
    direct_message::{DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DirectMessageDelete},
    ids::DeliveryId,
    wire::WireVersion,
};
use hub_store::mailbox::test_support::Fixture;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn authenticated_unknown_mailbox_packet_projects_one_placeholder_without_erasing_proof() {
    let f = Fixture::new();
    install(&f);
    let content = "application/vnd.hub.direct-message.future.v9";
    let copies = message_copies(&f, 1, 95, content, b"future encrypted body");
    let silent = message_copies(
        &f,
        1,
        98,
        "application/vnd.hub.direct-message-secret.v9",
        b"unknown sync content stays silent",
    );
    let account = f.local.account();
    let peer = f.peer.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    let mut events = app.subscribe_state_invalidations();
    receiver
        .receive(Fixture::stores()[0], copies[0].clone(), opportunity.lease())
        .await
        .unwrap();
    drop(opportunity);
    let parked = app
        .store()
        .mailbox()
        .parked_mailbox_page(account, u32::MAX, None, 64)
        .unwrap();
    assert_eq!(parked.rows.len(), 1);
    assert!(parked.rows[0].inner().unwrap().authority().is_some());
    let exact = parked.rows[0].exact_bytes().to_vec();
    let placeholders = app.message_history().placeholders(account, peer).unwrap();
    assert_eq!(placeholders.len(), 1);
    assert_eq!(
        placeholders[0].delivery_id,
        DeliveryId::from_bytes([95; 16])
    );
    assert_eq!(placeholders[0].content_type, content);
    assert!(
        app.message_history()
            .placeholders(AccountId::from_bytes([99; 32]), peer)
            .unwrap()
            .is_empty()
    );
    assert!(
        app.message_history()
            .placeholders(account, AccountId::from_bytes([99; 32]))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        app.store()
            .mailbox()
            .parked_mailbox_page(account, u32::MAX, None, 64)
            .unwrap()
            .rows[0]
            .exact_bytes(),
        exact
    );
    let mut seen = false;
    while let Ok(event) = events.try_recv() {
        seen |= event
            .scopes
            .as_slice()
            .contains(&crate::StateInvalidationScope::Conversation {
                peer_account_id: peer,
            });
    }
    assert!(seen);
    let opportunity = coordinator.begin().unwrap();
    receiver
        .receive(Fixture::stores()[1], copies[1].clone(), opportunity.lease())
        .await
        .unwrap();
    drop(opportunity);
    assert_eq!(
        app.message_history()
            .placeholders(account, peer)
            .unwrap()
            .len(),
        1
    );
    let opportunity = coordinator.begin().unwrap();
    receiver
        .receive(Fixture::stores()[0], silent[0].clone(), opportunity.lease())
        .await
        .unwrap();
    assert_eq!(
        app.message_history()
            .placeholders(account, peer)
            .unwrap()
            .len(),
        1
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn ordinary_mailbox_text_delete_commits_without_waking_file_cleanup() {
    let f = Fixture::new();
    install(&f);
    let base = message_copies(
        &f,
        1,
        96,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "delete this message",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let delete = message_copies(
        &f,
        1,
        97,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        &encode_canonical_body(&DirectMessageDelete {
            version: WireVersion::new(),
            target: hub_store::dm_id_fixtures::bound_id(f.peer.account(), 96),
            ext: Default::default(),
        })
        .unwrap(),
    );
    let account = f.local.account();
    let peer = f.peer.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    app.dm_pin_cleanup_requested.store(false, Ordering::Release);
    receiver
        .receive(Fixture::stores()[0], base[0].clone(), opportunity.lease())
        .await
        .unwrap();
    assert!(!app.dm_pin_cleanup_requested.load(Ordering::Acquire));
    receiver
        .receive(Fixture::stores()[0], delete[0].clone(), opportunity.lease())
        .await
        .unwrap();
    assert!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(!app.dm_pin_cleanup_requested.load(Ordering::Acquire));
    assert!(!app.store().content_pins().dm_cleanup_pending().unwrap());
}
