//! The real user-facing invite action resumes a fresh account whose startup signup failed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    AccountNetworkSupervisor, InitialVaultProtector, service_test_support::CurrentService,
};
use hub_net::EndpointMode;
use std::time::Duration;

#[tokio::test]
async fn outgoing_request_keeps_its_creator_binding_while_initial_credentials_resume() {
    let mut service = CurrentService::new(None).await;
    let (_friend_dir, friend, friend_node) = service.account().await;
    let router = crate::service_test_support::serve_requests(&friend, &friend_node);
    let invite = friend
        .current_friend_invite(friend_node.signing_device(), "Friend")
        .unwrap();
    service.pause().await;
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    service.configure(&app);
    let mut network = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let identity = network.identity().unwrap();
    assert!(
        app.store()
            .mailbox()
            .preferred_device_certificate(identity.account_id(), identity.device_id())
            .unwrap()
            .is_none()
    );
    assert!(
        app.store()
            .mailbox()
            .current_control_image(identity.account_id())
            .unwrap()
            .is_none()
    );
    service.resume().await;
    service.lookup(&network.push_network().unwrap().endpoint);
    let sent = network
        .request_friend_invite(
            invite,
            hub_core::friend::FriendDisplayName::new("Source".into()).unwrap(),
            None,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await
        .unwrap();
    let intent = app
        .store()
        .mailbox()
        .request_intent(identity.account_id(), *sent.delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    let signed = intent.request.decode().unwrap();
    let signer =
        hub_crypto::mailbox::verify_live_request_signature(&signed, signed.recipient).unwrap();
    assert_eq!(signer.device_id, identity.device_id());
    assert_eq!(signer.device_generation, identity.device_generation());
    // Direct first contact is valid before mailbox creation completes; later
    // foreground setup must still finish the original durable creation intent.
    app.set_mailbox_foreground(false);
    app.set_mailbox_foreground(true);
    tokio::time::timeout(Duration::from_secs(45), async {
        while !app
            .store()
            .mailbox()
            .initial_setup(identity.account_id())
            .unwrap()
            .unwrap()
            .completed
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        app.store()
            .mailbox()
            .initial_setup(identity.account_id())
            .unwrap()
            .unwrap()
            .completed
    );
    network.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
    friend_node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn pairing_finishes_reachable_creation_before_a_joiner_goes_offline() {
    let mut service = CurrentService::new(None).await;
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    service.configure(&app);
    service.pause().await;
    let mut network = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let identity = network.identity().unwrap();
    assert!(
        app.store()
            .mailbox()
            .current_control_image(identity.account_id())
            .unwrap()
            .is_none()
    );
    service.resume().await;
    service.lookup(&network.push_network().unwrap().endpoint);
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
    service.configure(&joiner);
    let pending = crate::PendingDevicePairing::start(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let Some(pairing_code) = pending.pairing_code() else {
        return;
    };
    let qr = hub_core::pairing_code::decode_pairing_qr(pairing_code).unwrap();
    let joining = tokio::spawn(pending.complete_with_match_for_test());
    network.approve_pairing_for_test(&qr).await.unwrap();
    joining.await.unwrap().unwrap();
    let owner = app
        .store()
        .mailbox()
        .current_sync_state(identity.account_id())
        .unwrap()
        .unwrap();
    assert!(
        app.store()
            .mailbox()
            .initial_setup(identity.account_id())
            .unwrap()
            .unwrap()
            .completed
    );
    assert!(
        app.store()
            .mailbox()
            .preferred_device_certificate(identity.account_id(), identity.device_id(),)
            .unwrap()
            .is_some()
    );
    assert!(
        owner
            .rosters
            .as_slice()
            .iter()
            .all(|roster| roster.decode().unwrap().slots.len() == 2)
    );
    let joined = joiner.unlock_local_device_windows().unwrap();
    let catalog = joiner.mailbox_catalog().unwrap();
    for exact in owner.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        joiner
            .store()
            .mailbox()
            .prepare_slot(
                identity.account_id(),
                joined.signing_device(),
                roster.store_id,
                catalog.pin(roster.store_id).unwrap().service_key(),
                None,
            )
            .unwrap();
    }
    // No joiner runtime is started: the approved slot and the main device's setup are durable.
    network.shutdown().await.unwrap();
    service.shutdown().await;
}

#[tokio::test]
async fn invite_setup_recovers_then_reuses_confirmed_discovery_offline() {
    let mut service = CurrentService::new(None).await;
    tokio::time::timeout(Duration::from_secs(90), async {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        service.configure(&app);
        service.pause().await;
        let mut network =
            AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let account = app.store().local_identity().unwrap().unwrap().account_id();
        assert!(
            app.store()
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .is_none()
        );
        assert!(
            !app.store()
                .mailbox()
                .initial_setup(account)
                .unwrap()
                .unwrap()
                .completed
        );
        let direct = tokio::time::timeout(
            Duration::from_secs(3),
            network.prepare_friend_invite(hub_core::time::unix_now_ms_saturating()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            direct
                .friend_invite
                .discovery()
                .unwrap()
                .ext
                .direct_card
                .is_some()
        );
        service.resume().await;
        app.set_mailbox_foreground(false);
        app.set_mailbox_foreground(true);
        service.lookup(&network.push_network().unwrap().endpoint);
        tokio::time::timeout(Duration::from_secs(45), async {
            while !app
                .store()
                .mailbox()
                .discovery_publication_confirmed(account)
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        let original = network
            .prepare_friend_invite(hub_core::time::unix_now_ms_saturating())
            .await
            .unwrap()
            .friend_invite;
        assert!(
            app.store()
                .mailbox()
                .initial_setup(account)
                .unwrap()
                .unwrap()
                .completed
        );
        assert!(
            app.store()
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .is_some()
        );
        service.pause().await;
        let cached = tokio::time::timeout(
            Duration::from_millis(500),
            network.prepare_friend_invite(hub_core::time::unix_now_ms_saturating()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            cached.friend_invite.discovery_bytes(),
            original.discovery_bytes()
        );
        network.shutdown().await.unwrap();
        service.resume().await;
        service.shutdown().await;
    })
    .await
    .unwrap();
}
