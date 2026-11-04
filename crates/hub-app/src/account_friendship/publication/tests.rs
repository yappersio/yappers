//! The real user-facing invite action resumes a fresh account whose startup signup failed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    AccountNetworkSupervisor, InitialVaultProtector, service_test_support::CurrentService,
};
use hub_net::EndpointMode;
use std::time::Duration;

#[tokio::test]
async fn invite_setup_recovers_then_reuses_confirmed_discovery_offline() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let mut service = CurrentService::new(None).await;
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
