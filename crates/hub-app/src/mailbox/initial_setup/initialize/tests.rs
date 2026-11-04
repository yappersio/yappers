//! Durable creation intent resumes after restart and is consumed by the first verified owner image.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};
use hub_crypto::{VaultPassword, VaultRecordKind};

#[tokio::test]
async fn pairing_before_signup_collects_current_device_proofs_and_finishes_creation() {
    let service = crate::service_test_support::CurrentService::new(None).await;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    let (_sibling_dir, sibling, keys) = crate::paired_account_test_support::join(
        &app,
        &VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
    )
    .await;
    service.configure(&app);
    service.lookup(node.endpoint());
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    assert!(matches!(initialize(&app, &root, &node, now).await,
        Err(InitialSetupError::Repository(e)) if matches!(*e, hub_store::mailbox::MailboxError::PendingAuthority)));
    assert!(
        app.store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    for pending in app
        .store()
        .mailbox()
        .pending_store_enrollments(account)
        .unwrap()
    {
        assert_eq!(pending.missing.as_slice(), &[keys.device_id()]);
        let proof = keys
            .mailbox_enrollment_signer()
            .propose(account, &pending.certificate.decode().unwrap())
            .unwrap();
        app.store()
            .mailbox()
            .record_enrollment_proposal(account, proof)
            .unwrap();
    }
    initialize(&app, &root, &node, now).await.unwrap();
    let state = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert!(
        app.store()
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
    for exact in state.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        assert_eq!(roster.slots.len(), 2);
        let key = keys
            .derive_mailbox_slot(roster.store_id, roster.allocation)
            .unwrap()
            .public_key();
        assert!(
            roster
                .slots
                .as_slice()
                .iter()
                .any(|slot| slot.decode().unwrap().slot_key == key.into_bytes())
        );
    }
    service.configure(&sibling);
    let catalog = sibling.mailbox_catalog().unwrap();
    let prepared = sibling
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    sibling
        .store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(sibling_node.endpoint());
    let card = sibling_node.prepare_local_hub_card(&sibling, now).unwrap();
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if sibling
            .publish_prepared_authority(
                sibling_node.identity(),
                sibling_node.endpoint(),
                &keys,
                &card,
                now,
            )
            .await
            .unwrap()
            .complete()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < until,
            "paired publication converges"
        );
        tokio::task::yield_now().await;
    }
    let certificate = sibling
        .store()
        .mailbox()
        .preferred_device_certificate(account, keys.device_id())
        .unwrap()
        .unwrap()
        .decode()
        .unwrap();
    assert!(certificate.pending);
    let evidence = crate::mailbox::send::materialize::authority_template(
        sibling.store(),
        &keys,
        account,
        card.card().unsigned.manifest_id,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .unwrap();
    assert!(
        evidence.activation.is_some(),
        "a pending certificate retains its accepted activation even on an active slot"
    );
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    sibling_node.shutdown().await;
    assert!(matches!(
        initialize(&app, &root, &node, now).await,
        Err(InitialSetupError::Binding)
    ));
    node.shutdown().await;
    service.shutdown().await;
}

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
