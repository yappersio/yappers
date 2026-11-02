//! Durable creation intent resumes after restart and is consumed by the first verified owner image.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};
use hub_crypto::{VaultPassword, VaultRecordKind};

#[tokio::test]
async fn restart_resumes_only_unconsumed_creation_intent() {
    let service = crate::service_test_support::CurrentService::new(None).await;
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("initial-mailbox-reopen");
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let account = app.store().local_identity().unwrap().unwrap().account_id();
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let node = app
        .unlock_local_device_password(&password, now)
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, VaultRecordKind::Root),
            &password,
            now,
        )
        .unwrap();
    service.configure(&app);
    service.lookup(node.endpoint());
    initialize(&app, &root, &node, now).await.unwrap();
    assert!(
        app.store()
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
    assert!(matches!(
        initialize(&app, &root, &node, now).await,
        Err(InitialSetupError::Binding)
    ));
    assert!(
        app.store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_some()
    );
    node.shutdown().await;
    service.shutdown().await;
}
