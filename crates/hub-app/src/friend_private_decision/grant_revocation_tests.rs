//! MC-3: a block revokes the contact write grants the blocked account holds in this account's
//! mailbox stores, over a real local mailbox service.
#![allow(clippy::unwrap_used)]

use hub_core::{
    ids::AccountId,
    mailbox::grants::{Grant, GrantKind, GrantState},
};

use crate::service_test_support::CurrentService;

#[tokio::test]
async fn blocking_an_account_revokes_its_contact_grants() {
    let service = CurrentService::new(None).await;
    let (_dir, app, node) = service.account().await;
    let account = node.identity().account_id();
    let device = node.shared_signing_device();
    let peer = AccountId::from_bytes([0x5a; 32]);
    let catalog = app.mailbox_catalog().unwrap();
    let stores = crate::mailbox::tickets::prepare_reply_grants(
        true,
        app.store(),
        account,
        peer,
        &device,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .unwrap();
    assert!(!stores.is_empty());
    let grants = stores
        .iter()
        .map(|store| {
            let ticket = app
                .store()
                .mailbox()
                .owned_contact_ticket(account, peer, *store)
                .unwrap();
            (*store, ticket.grant_id)
        })
        .collect::<Vec<_>>();
    let state = |store, id| {
        let decision = app
            .store()
            .mailbox()
            .own_grant_decision(account, store, GrantKind::WRITE, id)
            .unwrap()
            .unwrap();
        hub_core::codec::decode_canonical_body::<Grant>(
            decision.decode().unwrap().payload.as_slice(),
        )
        .unwrap()
        .state
    };
    for (store, id) in &grants {
        assert_eq!(state(*store, *id), GrantState::ACTIVE);
    }
    app.friend_private_decisions()
        .block(&device, peer, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    for (store, id) in &grants {
        assert_eq!(state(*store, *id), GrantState::REVOKED, "store {store:?}");
    }
    node.shutdown().await;
    service.shutdown().await;
}
