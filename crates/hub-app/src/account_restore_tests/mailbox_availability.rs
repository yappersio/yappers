//! A real words restore survives one unavailable source and a post-finalize slot failure.
use super::*;
use crate::service_test_support::{ACCOUNT_PASSWORD, CurrentService};
use hub_net::EndpointMode;
use std::sync::{Arc, atomic::Ordering};
use tokio::time::{Duration, timeout};

#[tokio::test]
async fn words_restore_retries_slot_admission_and_becomes_ready_with_one_store_down() {
    let services = CurrentService::pair().await;
    timeout(Duration::from_secs(240), run(services))
        .await
        .unwrap();
}

async fn run(mut services: CurrentService) {
    let owner_dir = tempfile::tempdir().unwrap();
    let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    owner
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let node = owner
        .unlock_local_device_password(&password, now)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let root = owner
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(
                node.identity().account_id(),
                hub_crypto::VaultRecordKind::Root,
            ),
            &password,
            now,
        )
        .unwrap();
    services.bootstrap(&owner, &node, &root).await;
    owner.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    services.pause().await;

    let directory = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    services.configure(&restored);
    restored
        .import_account_platform_user(WORDS, Some(&password))
        .await
        .unwrap();
    restored
        .account_restore
        .fail_slot_admissions
        .store(1, Ordering::Release);
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let mut progress = runtime.subscribe();
    let mut saw_finalized_failure = false;
    loop {
        let status = progress.borrow().clone();
        if status.phase == AccountRestorePhase::Incomplete
            && status.reason == Some(crate::AccountRestoreReason::ActivationFailed)
        {
            assert!(restored.store().local_identity().unwrap().is_some());
            assert!(status.retrying && status.retry_at_ms.is_some());
            saw_finalized_failure = true;
        }
        if status.phase == AccountRestorePhase::Ready {
            break;
        }
        if status.phase == AccountRestorePhase::Incomplete {
            assert!(status.retrying, "restore stopped: {status:?}");
        }
        progress.changed().await.unwrap_or_else(|error| {
            panic!(
                "restore owner ended: {error}; watch={:?}; journal={:?}; identity={:?}",
                progress.borrow(),
                restored.store().pending_account_restore().unwrap(),
                restored.store().local_identity().unwrap(),
            )
        });
    }
    assert!(
        saw_finalized_failure,
        "the failure happened after identity finalization"
    );
    assert_eq!(
        restored
            .account_restore
            .fail_slot_admissions
            .load(Ordering::Acquire),
        0
    );
    assert!(restored.account_restore_freshness_uncertain());
    runtime.shutdown().await.unwrap();
    let identity = restored.activate_local_account().unwrap().unwrap();
    let mut network =
        crate::AccountNetworkRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    services.lookup(network.endpoint());
    network.reconcile_routes().await.unwrap();
    let poll = restored
        .mailbox_resources
        .get(identity.account_id())
        .unwrap()
        .fetch_wake
        .lock()
        .unwrap()
        .as_ref()
        .expect("the restored network owns receive polling")
        .clone();
    let report = poll.poll_now().await.unwrap();
    assert_eq!(report.stores_connected, 1);
    assert_eq!(report.stores_selected, 2);
    network.shutdown().await.unwrap();
    services.resume().await;
    services.shutdown().await;
}
