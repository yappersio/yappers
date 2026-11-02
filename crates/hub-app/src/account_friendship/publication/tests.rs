//! The real user-facing invite action resumes a fresh account whose startup signup failed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    AccountNetworkSupervisor, InitialVaultProtector, service_test_support::CurrentService,
};
use hub_net::EndpointMode;

#[tokio::test]
async fn invite_action_resumes_unused_creation_setup_after_an_unavailable_startup() {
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
        service.resume().await;
        service.lookup(&network.push_network().unwrap().endpoint);
        network
            .prepare_friend_invite(hub_core::time::unix_now_ms_saturating())
            .await
            .unwrap();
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
        network.shutdown().await.unwrap();
        service.shutdown().await;
    })
    .await
    .unwrap();
}
