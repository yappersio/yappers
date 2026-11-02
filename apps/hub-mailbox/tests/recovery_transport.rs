//! Current encrypted recovery is seed-bound and only usable owned slots can complete restore.
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_app::{
    AccountRestorePhase, AccountRestoreRuntime, HubApp, InitialVaultProtector,
    mailbox::restore::{RecoveryDownload, download_recovery},
};
use hub_crypto::{VaultPassword, VaultRecordKind};
use hub_net::{EndpointMode, short_code_registry::MemoryShortCodeRegistry};
use service::{ACCOUNT_PASSWORD, CurrentService};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn encrypted_recovery_opens_with_its_seed_and_an_unallocated_wrong_root_cannot_read_it() {
    let service = CurrentService::new(None).await;
    let (_directory, owner, node) = service.account().await;
    let account = node.identity().account_id();
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let root = owner
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, VaultRecordKind::Root),
            &password,
            now(),
        )
        .unwrap();
    let catalog = owner.mailbox_catalog().unwrap();
    let source = catalog.stores().next().unwrap().pin().store_id();
    let recovered = download_recovery(
        &owner,
        node.endpoint(),
        RecoveryDownload {
            root: &root,
            attempt: [3; 16],
            resume: None,
            store: source,
            now_ms: now(),
        },
    )
    .await
    .unwrap();
    assert_eq!(recovered.candidate.unwrap().authority().account(), account);
    let wrong_dir = tempfile::tempdir().unwrap();
    let wrong = Arc::new(HubApp::open(Some(wrong_dir.path())).unwrap());
    wrong
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    service.configure(&wrong);
    let stranger = wrong
        .unlock_local_device_password(&password, now())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(stranger.endpoint());
    let wrong_id = stranger.identity().account_id();
    let wrong_root = wrong
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(wrong_id, VaultRecordKind::Root),
            &password,
            now(),
        )
        .unwrap();
    assert!(
        download_recovery(
            &wrong,
            stranger.endpoint(),
            RecoveryDownload {
                root: &wrong_root,
                attempt: [4; 16],
                resume: None,
                store: source,
                now_ms: now()
            }
        )
        .await
        .is_err()
    );
    assert!(
        wrong
            .store()
            .mailbox()
            .current_control_image(wrong_id)
            .unwrap()
            .is_none()
    );
    stranger.shutdown().await;
    node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn words_restore_retains_the_recovered_secret_and_old_slots_before_becoming_ready() {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter("hub_app::account_restore=debug,hub_app::mailbox::restore=debug")
        .try_init();
    let service = CurrentService::new(None).await;
    let (_directory, owner, node) = service.account().await;
    let account = node.identity().account_id();
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let words = {
        let root = owner
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(account, VaultRecordKind::Root),
                &password,
                now(),
            )
            .unwrap();
        root.backup_words()
    };
    let before = owner
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    node.shutdown().await;
    drop(owner);
    let directory = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    service.configure(&restored);
    restored
        .short_codes()
        .use_registry(Arc::new(MemoryShortCodeRegistry::default()));
    restored
        .import_account(words.as_str(), InitialVaultProtector::Password(&password))
        .unwrap();
    let runtime = AccountRestoreRuntime::start_with_password(
        Arc::clone(&restored),
        EndpointMode::LocalOnly,
        VaultPassword::new(ACCOUNT_PASSWORD),
        now(),
    )
    .await
    .unwrap();
    for _ in 0..180 {
        let status = runtime.status();
        if status.phase == AccountRestorePhase::Ready {
            break;
        }
        assert!(status.retrying, "restore stopped before Ready: {status:?}");
        if let Some(endpoint) = runtime.active_endpoint_for_lab() {
            service.lookup(&endpoint);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        runtime.status().phase,
        AccountRestorePhase::Ready,
        "{:?}",
        runtime.status()
    );
    let after = restored
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert!(before.mrs == after.mrs);
    for old in before.rosters.as_slice() {
        let old = old.decode().unwrap();
        let current = after
            .rosters
            .as_slice()
            .iter()
            .map(|value| value.decode().unwrap())
            .find(|value| value.store_id == old.store_id)
            .unwrap();
        assert_eq!(current.slots.len(), old.slots.len() + 1);
        assert!(
            old.slots
                .as_slice()
                .iter()
                .all(|slot| current.slots.as_slice().contains(slot))
        );
    }
    assert!(
        restored
            .store()
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .is_none()
    );
    runtime.shutdown().await.unwrap();
    service.shutdown().await;
}
fn now() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
