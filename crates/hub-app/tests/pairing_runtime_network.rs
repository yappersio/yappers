#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use hub_app::{
    AccountNetworkRefresh, AccountNetworkSupervisor, DefaultMailboxRoute, DevicePairingError,
    DevicePairingProgress, HubApp, InitialVaultProtector, PairingApproverServer,
    PendingDevicePairing, PendingPairingRecovery,
};
use hub_core::pairing_code::decode_pairing_qr;
use hub_crypto::VaultRecordKind;
use hub_net::{EndpointConfig, EndpointMode};
use hub_store::{LocalIdentityKind, VaultKey};
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn pending_pairing_cancel_shuts_down_without_installing_identity() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let pending = PendingDevicePairing::start(Arc::clone(&app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert!(pending.expires_at_ms() > 0);

    let result = pending.complete_until(async {}, |_| {}).await;
    assert!(matches!(result, Err(DevicePairingError::Cancelled)));
    assert!(app.store().local_identity().unwrap().is_none());
}

#[tokio::test]
async fn local_root_and_joiner_pair_catch_up_and_adopt_device_only_identity() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = tokio::time::timeout(
            Duration::from_secs(10),
            PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly),
        )
        .await
        .expect("joiner start")
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pending.complete());

        let server = tokio::time::timeout(
            Duration::from_secs(20),
            PairingApproverServer::approve(Arc::clone(&approver), &qr, EndpointMode::LocalOnly),
        )
        .await
        .expect("approver bootstrap")
        .unwrap();
        let report = tokio::time::timeout(Duration::from_secs(20), joiner_task)
            .await
            .expect("joiner catch-up")
            .unwrap()
            .unwrap();
        assert_eq!(report.identity.kind(), LocalIdentityKind::Paired);
        assert_eq!(report.identity.account_id(), server.report().account_id);
        assert_eq!(report.identity.device_id(), server.report().device_id);
        assert!(
            joiner
                .store()
                .vault()
                .load(VaultKey::new(
                    report.identity.account_id(),
                    VaultRecordKind::Root,
                ))
                .is_err()
        );
        assert!(
            report
                .catch_up
                .ready
                .writer_authority
                .manifest_id()
                .is_some()
        );
        server.shutdown().await.unwrap();
    })
    .await
    .expect("local pairing runtime must not hang");
}

#[tokio::test]
async fn cancellation_after_bootstrap_reopens_as_quarantined_identity() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let mut cancel = Some(cancel);
        let joiner_task = tokio::spawn(pending.complete_until(
            async move {
                let _ = cancelled.await;
            },
            move |progress| {
                if progress == DevicePairingProgress::CatchingUp
                    && let Some(cancel) = cancel.take()
                {
                    let _ = cancel.send(());
                }
            },
        ));

        let approver_result = tokio::time::timeout(
            Duration::from_secs(20),
            PairingApproverServer::approve(Arc::clone(&approver), &qr, EndpointMode::LocalOnly),
        )
        .await
        .expect("approver attempt");
        let result = joiner_task.await.unwrap();
        assert!(matches!(result, Err(DevicePairingError::Cancelled)));
        assert!(joiner.store().local_identity().unwrap().is_none());
        let pending_identity = joiner.store().pending_paired_identity().unwrap().unwrap();
        let account_id = pending_identity.account_id();
        assert_eq!(
            joiner
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .unwrap()
                .stage,
            hub_store::PairingBootstrapStage::CatchingUp
        );
        let server = approver_result.unwrap();
        drop(joiner);

        let reopened = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        assert!(reopened.store().local_identity().unwrap().is_none());
        assert_eq!(
            reopened
                .store()
                .pending_paired_identity()
                .unwrap()
                .unwrap()
                .account_id(),
            account_id
        );
        assert!(matches!(
            PendingDevicePairing::start(Arc::clone(&reopened), EndpointMode::LocalOnly).await,
            Err(DevicePairingError::RecoveryRequired)
        ));
        let recovery =
            PendingPairingRecovery::start(Arc::clone(&reopened), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let report = recovery
            .complete_until(std::future::pending(), |_| {})
            .await
            .unwrap();
        assert_eq!(report.identity.account_id(), account_id);
        assert_eq!(
            reopened.store().local_identity().unwrap(),
            Some(report.identity)
        );
        server.shutdown().await.unwrap();
    })
    .await
    .expect("cancelled pairing recovery must not hang");
}

#[tokio::test]
async fn account_network_approves_pairing_without_changing_endpoint_identity() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[91; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let mut supervisor = AccountNetworkSupervisor::start(
            Arc::clone(&approver),
            EndpointMode::LocalOnly,
            mailbox_route,
        )
        .await
        .unwrap();
        let endpoint_before = supervisor.endpoint_addr().unwrap().id;

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pending.complete());

        let approved = supervisor.approve_pairing(&qr).await.unwrap();
        let AccountNetworkRefresh::Restarted {
            restart_count,
            current_manifest_id,
            ..
        } = approved.network_refresh
        else {
            panic!("device authorization must restart account protocols");
        };
        assert_eq!(restart_count, 1);
        assert_eq!(approved.bootstrap.manifest_id, current_manifest_id);
        assert_eq!(supervisor.restart_count(), 1);
        assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint_before);

        let joined = joiner_task.await.unwrap().unwrap();
        assert_eq!(joined.identity.kind(), LocalIdentityKind::Paired);
        assert_eq!(joined.identity.account_id(), approved.bootstrap.account_id);
        assert_eq!(joined.identity.device_id(), approved.bootstrap.device_id);

        supervisor.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("account-network pairing must not hang");
}
