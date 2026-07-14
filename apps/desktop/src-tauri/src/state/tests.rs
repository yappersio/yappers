use super::*;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn empty_store_reports_uninitialized_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let snapshot = state.snapshot().unwrap();

    assert_eq!(snapshot.revision, 0);
    assert!(snapshot.backend.store_open);
    assert_eq!(
        snapshot.backend.schema_version,
        snapshot.backend.supported_schema_version
    );
    assert!(matches!(snapshot.account, AccountSnapshot::Uninitialized));
}

#[cfg(windows)]
#[tokio::test]
async fn create_returns_seed_once_and_redacts_debug() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let created = state.create_account().await.unwrap();

    assert_eq!(created.snapshot.revision, 1);
    let AccountSnapshot::Ready(ready) = &created.snapshot.account else {
        panic!("created account should be ready");
    };
    assert!(ready.profile.is_none());
    assert!(ready.friend_code.is_none());
    assert!(ready.contacts.is_empty());
    let serialized = serde_json::to_value(&created.snapshot.account).unwrap();
    assert_eq!(serialized["state"], "ready");
    assert_eq!(serialized["accountId"], ready.account_id);
    assert_eq!(serialized["profile"], serde_json::Value::Null);
    assert_eq!(serialized["contacts"], serde_json::json!([]));
    assert_eq!(created.backup_words.split_whitespace().count(), 12);
    assert!(!format!("{created:?}").contains(created.backup_words.as_str()));
    assert!(matches!(
        state.create_account().await,
        Err(DesktopStateError::AccountExists)
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn import_validates_seed_and_advances_revision() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state.import_account("not a seed phrase".to_owned()).await,
        Err(DesktopStateError::InvalidSeedPhrase)
    ));
    let imported = state.import_account(MNEMONIC.to_owned()).await.unwrap();
    assert_eq!(imported.revision, 1);
    assert!(matches!(imported.account, AccountSnapshot::Ready(_)));
}

#[tokio::test]
async fn import_rejects_oversized_input_before_parsing() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .import_account("x".repeat(MAX_SEED_INPUT_BYTES + 1))
            .await,
        Err(DesktopStateError::SeedInputTooLong)
    ));
}

#[tokio::test]
async fn contact_commands_reject_malformed_ids_before_unlock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .ignore_contact("a".repeat(1_000_000), "bad".to_owned())
            .await,
        Err(DesktopStateError::InvalidAccountId)
    ));
    assert!(matches!(
        state
            .ignore_contact("00".repeat(32), "a".repeat(1_000_000))
            .await,
        Err(DesktopStateError::InvalidRequestId)
    ));
    assert!(matches!(
        state.block_contact("bad".to_owned()).await,
        Err(DesktopStateError::InvalidAccountId)
    ));
}

#[tokio::test]
async fn pairing_rejects_oversized_or_malformed_code_before_network_work() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();

    assert!(matches!(
        state
            .approve_pairing("x".repeat(MAX_PAIRING_CODE_INPUT_BYTES + 1))
            .await,
        Err(DesktopStateError::PairingCodeTooLong)
    ));
    assert!(matches!(
        state.approve_pairing("not-a-pairing-code".to_owned()).await,
        Err(DesktopStateError::InvalidPairingCode)
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn queued_pairing_cannot_restart_network_after_shutdown_begins() {
    use std::sync::Arc;

    use hub_app::{HubApp, PendingDevicePairing};
    use hub_net::EndpointMode;

    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(account_directory.path())).unwrap();
    state.import_account(MNEMONIC.to_owned()).await.unwrap();
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start(joiner, EndpointMode::LocalOnly)
        .await
        .unwrap();
    let pairing_code = pending.pairing_code().to_owned();

    let operation = state.operations.lock().await;
    let approve = state.approve_pairing(pairing_code);
    tokio::pin!(approve);
    tokio::select! {
        result = &mut approve => panic!("pairing completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    let shutdown = state.shutdown_network();
    tokio::pin!(shutdown);
    tokio::select! {
        result = &mut shutdown => panic!("shutdown completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    drop(operation);

    assert!(matches!(
        approve.await,
        Err(DesktopStateError::PairingUnavailable)
    ));
    let _ = shutdown.await;
    assert!(!state.network.lock().await.is_running());
    drop(pending);
}

#[cfg(windows)]
#[tokio::test]
async fn serialized_create_response_contains_seed_but_not_debug_label() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let created = state.create_account().await.unwrap();
    let encoded = serde_json::to_string(&created).unwrap();

    assert!(encoded.contains("backupWords"));
    assert!(encoded.contains(created.backup_words.as_str()));
    assert!(!encoded.contains("[REDACTED]"));
}

#[cfg(windows)]
#[tokio::test]
async fn account_network_starts_after_onboarding_and_stops_explicitly() {
    use hub_mailbox::{MailboxService, MailboxServiceConfig};
    use hub_net::EndpointMode;

    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let account_directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(account_directory.path()),
        Some(DesktopNetworkConfig::local(route)),
    )
    .unwrap();

    let created = state.create_account().await.unwrap();
    assert!(matches!(
        created.snapshot.backend.network,
        NetworkSnapshot::WaitingForAccount
    ));
    let started_revision = state.start_network().await.unwrap();
    let started = state.snapshot().unwrap();
    assert_eq!(started.revision, started_revision);
    assert!(matches!(started.backend.network, NetworkSnapshot::Ready));
    let AccountSnapshot::Ready(account) = started.account else {
        panic!("created account should be ready");
    };
    assert!(account.friend_code.is_some());

    let external_revision = state.apply_account_state_change(None).await.unwrap();
    let reconciled = state.snapshot().unwrap();
    assert_eq!(reconciled.revision, external_revision);
    assert!(matches!(reconciled.backend.network, NetworkSnapshot::Ready));

    assert!(matches!(
        state.ignore_contact("22".repeat(32), "33".repeat(16)).await,
        Err(DesktopStateError::FriendDecision)
    ));
    assert!(matches!(
        state.snapshot().unwrap().backend.network,
        NetworkSnapshot::Ready
    ));

    let operation = state.operations.lock().await;
    let queued_change = state.apply_account_state_change(None);
    let shutdown = state.shutdown_network();
    tokio::pin!(queued_change);
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        result = &mut queued_change => panic!("queued change completed early: {result:?}"),
        result = &mut shutdown => panic!("shutdown completed while operation lock held: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    drop(operation);

    assert_eq!(queued_change.await, None);
    let stopped_revision = shutdown.await.unwrap();
    let stopped = state.snapshot().unwrap();
    assert_eq!(stopped.revision, stopped_revision);
    assert!(matches!(stopped.backend.network, NetworkSnapshot::Stopped));

    mailbox.shutdown().await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn desktop_pairing_reuses_account_network_and_returns_real_device() {
    use std::sync::Arc;

    use hub_app::{HubApp, PendingDevicePairing};
    use hub_mailbox::{MailboxService, MailboxServiceConfig};
    use hub_net::EndpointMode;

    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = MailboxService::start(
            MailboxServiceConfig::load_or_create(
                Some(mailbox_directory.path()),
                EndpointMode::LocalOnly,
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let route =
            hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let approver_directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(approver_directory.path()),
            Some(DesktopNetworkConfig::local(route)),
        )
        .unwrap();
        state.import_account(MNEMONIC.to_owned()).await.unwrap();
        state.start_network().await.unwrap();

        let joiner_directory = tempfile::tempdir().unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let pairing_code = pending.pairing_code().to_owned();
        let joiner_task = tokio::spawn(pending.complete());

        let approved = state.approve_pairing(pairing_code).await.unwrap();
        let joined = joiner_task.await.unwrap().unwrap();
        assert_eq!(
            approved.paired_device_id,
            encode_id(joined.identity.device_id().as_bytes())
        );
        assert_eq!(
            approved.paired_device_generation,
            joined.identity.device_generation()
        );
        assert!(matches!(
            approved.snapshot.backend.network,
            NetworkSnapshot::Ready
        ));

        state.shutdown_network().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("desktop pairing must not hang");
}
