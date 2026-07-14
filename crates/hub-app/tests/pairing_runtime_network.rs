#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use hub_app::{
    AccountNetworkRefresh, AccountNetworkSupervisor, DefaultMailboxRoute, HubApp,
    InitialVaultProtector, PairingApproverServer, PendingDevicePairing,
};
use hub_core::pairing_code::decode_pairing_qr;
use hub_crypto::VaultRecordKind;
use hub_net::{EndpointConfig, EndpointMode};
use hub_store::{LocalIdentityKind, VaultKey};
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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
