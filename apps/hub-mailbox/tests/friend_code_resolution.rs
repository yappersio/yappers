//! Full and permanent friend discovery import actual current authority through an explicit service pin.
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_net::short_code_registry::MemoryShortCodeRegistry;
use service::CurrentService;
use std::sync::Arc;

#[tokio::test]
async fn permanent_lookup_and_full_invite_share_verified_current_authority_without_acceptance() {
    let service = CurrentService::new(None).await;
    let (_a_directory, alice, a_node) = service.account().await;
    let (_b_directory, bob, b_node) = service.account().await;
    let account = a_node.identity().account_id();
    let peer = b_node.identity().account_id();
    let invite = bob
        .current_friend_invite(b_node.shared_signing_device().as_ref(), "Bob")
        .unwrap();
    assert!(
        invite
            .discovery()
            .unwrap()
            .mailbox()
            .unwrap()
            .authority
            .decode()
            .unwrap()
            .is_latest()
    );
    let registry = Arc::new(MemoryShortCodeRegistry::default());
    alice.short_codes().use_registry(registry.clone());
    let now = hub_core::time::unix_now_ms_saturating();
    let permanent = bob
        .short_codes()
        .permanent_friend_code(registry.as_ref(), &invite, now)
        .await
        .unwrap();
    let code = hub_core::friend_code::FriendCode::parse(&permanent.encode()).unwrap();
    assert!(code.encode().starts_with("YAPPERS:"));
    assert_eq!(code.encode().len(), 34);
    let resolved = hub_app::resolve_friend_code(&alice, &a_node, code)
        .await
        .unwrap();
    assert_eq!(resolved.imported().account_id(), peer);
    let full =
        hub_app::import_friend_invite_on_endpoint(&alice, a_node.endpoint(), account, &invite)
            .await
            .unwrap();
    assert_eq!(full.imported().account_id(), peer);
    assert!(
        alice
            .store()
            .mailbox()
            .load_ticket(account, peer)
            .unwrap()
            .is_none()
    );
    assert!(
        alice
            .rebuild_account_view(account)
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .is_empty()
    );
    a_node.shutdown().await;
    b_node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn root_authorized_discovery_uses_scoped_services_and_keeps_the_global_catalog_empty() {
    let service = CurrentService::new(None).await;
    let (_a_directory, alice, a_node) = service.account().await;
    let (_b_directory, bob, b_node) = service.account().await;
    let invite = bob
        .current_friend_invite(b_node.shared_signing_device().as_ref(), "Bob")
        .unwrap();
    let empty = hub_net::mailbox_catalog::MailboxCatalog::from_configuration(Vec::new())
        .unwrap()
        .catalog;
    alice.configure_mailbox_catalog(empty).unwrap();
    let imported = hub_app::import_friend_invite_on_endpoint(
        &alice,
        a_node.endpoint(),
        a_node.identity().account_id(),
        &invite,
    )
    .await
    .unwrap();
    assert_eq!(
        imported.imported().account_id(),
        b_node.identity().account_id()
    );
    assert!(alice.mailbox_catalog().unwrap().stores().next().is_none());
    assert!(alice.mailbox_catalog().unwrap().source_entries().is_empty());
    a_node.shutdown().await;
    b_node.shutdown().await;
    service.shutdown().await;
}
