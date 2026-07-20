#![cfg(windows)]

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_app::{
    AccountNetworkRefresh, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    AccountProtocolServer, AccountSyncRuntimeConfig, DefaultMailboxRoute, DevicePairingError,
    DevicePairingProgress, HubApp, InitialVaultProtector, PairingApproverServer,
    PendingDevicePairing, PendingPairingRecovery, ProfileTextUpdate,
};
use hub_core::domain::ProfileDisplayName;
use hub_core::pairing_code::decode_pairing_qr;
use hub_crypto::{OsEntropy, VaultRecordKind};
use hub_net::{EndpointConfig, EndpointMode, PairingClient};
use hub_store::{LocalIdentityKind, PairingBootstrapStage, TransportBindingSelector, VaultKey};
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
async fn authorized_before_bootstrap_restart_recovers_and_finalizes_device_only_identity() {
    tokio::time::timeout(Duration::from_secs(90), async {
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
        let joiner_task = tokio::spawn(pending.complete_until(
            async move {
                let _ = cancelled.await;
            },
            |_| {},
        ));

        let approver_node = approver
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let approver_endpoint_id = approver_node.endpoint().id();
        let approver_direct_addresses = approver_node
            .endpoint()
            .addr()
            .ip_addrs()
            .copied()
            .collect::<Vec<_>>();
        let approver_device = approver_node.shared_signing_device();
        let now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let prepared = approver
            .prepare_pairing_transcript(&approver_node, &qr, now_ms, &mut OsEntropy)
            .unwrap();
        let transcript = prepared.transcript().clone();
        let destination = prepared.destination();
        PairingClient::new()
            .confirm(
                approver_node.endpoint(),
                destination.clone(),
                &transcript,
                &qr.session_secret,
                approver_device.encryption_key(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let approval = approver.pairing_approval();
        let received = approval
            .request_authorization(approver_node.endpoint(), destination, transcript)
            .await
            .unwrap();
        let prepared_authorization = approval.prepare_root_authorization(received).unwrap();
        let authorized = approval
            .authorize_with_root(
                approver.unlock_local_root_windows().unwrap(),
                prepared_authorization,
            )
            .unwrap();
        let account_id = authorized.account_id();
        let joined_device_id = authorized.device_id();
        approver.activate_local_account().unwrap().unwrap();

        let pending_identity = joiner.store().pending_paired_identity().unwrap().unwrap();
        assert_eq!(pending_identity.account_id(), account_id);
        assert_eq!(pending_identity.device_id(), joined_device_id);
        assert!(joiner.store().local_identity().unwrap().is_none());
        assert!(
            joiner
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .is_none()
        );

        cancel.send(()).unwrap();
        let cancelled = joiner_task.await.unwrap();
        assert!(matches!(cancelled, Err(DevicePairingError::Cancelled)));
        approver_node.shutdown().await;
        drop(joiner);

        let reopened = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        assert!(reopened.store().local_identity().unwrap().is_none());
        assert!(
            reopened
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .is_none()
        );
        let server = AccountProtocolServer::start(Arc::clone(&approver), EndpointMode::LocalOnly)
            .await
            .unwrap();
        assert_eq!(server.endpoint().id(), approver_endpoint_id);
        assert_eq!(
            server
                .endpoint()
                .addr()
                .ip_addrs()
                .copied()
                .collect::<Vec<_>>(),
            approver_direct_addresses
        );

        let recovery =
            PendingPairingRecovery::start(Arc::clone(&reopened), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let report = recovery
            .complete_until(std::future::pending(), |_| {})
            .await
            .unwrap();
        assert_eq!(report.identity.kind(), LocalIdentityKind::Paired);
        assert_eq!(report.identity.account_id(), account_id);
        assert_eq!(report.identity.device_id(), joined_device_id);
        assert_eq!(
            reopened.store().local_identity().unwrap(),
            Some(report.identity)
        );
        let bootstrap = reopened
            .store()
            .pairing_bootstraps()
            .get(account_id)
            .unwrap()
            .unwrap();
        assert_eq!(bootstrap.stage, PairingBootstrapStage::Ready);
        assert!(bootstrap.ready.is_some());
        assert!(
            report
                .catch_up
                .ready
                .writer_authority
                .manifest_id()
                .is_some()
        );
        assert!(
            reopened
                .store()
                .vault()
                .load(VaultKey::new(account_id, VaultRecordKind::Root))
                .is_err()
        );
        assert!(
            reopened
                .store()
                .pending_paired_identity()
                .unwrap()
                .is_none()
        );

        server.shutdown().await.unwrap();
    })
    .await
    .expect("authorized-before-bootstrap recovery must not hang");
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

#[tokio::test]
async fn account_network_continuously_syncs_later_profile_changes() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[92; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let config = AccountNetworkRuntimeConfig {
            account_sync: AccountSyncRuntimeConfig::new(
                Duration::from_millis(100),
                Duration::from_millis(50),
            )
            .unwrap(),
            ..AccountNetworkRuntimeConfig::default()
        };
        let mut approver_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&approver),
            EndpointMode::LocalOnly,
            mailbox_route.clone(),
            config,
        )
        .await
        .unwrap();

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pending.complete());
        approver_network.approve_pairing(&qr).await.unwrap();
        let joined = joiner_task.await.unwrap().unwrap();

        let mut joiner_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            mailbox_route,
            config,
        )
        .await
        .unwrap();
        assert_eq!(
            approver_network.route_report().unwrap().account_sync_routes,
            1
        );
        assert_eq!(
            joiner_network.route_report().unwrap().account_sync_routes,
            1
        );

        // LocalOnly intentionally has no EndpointId discovery. Exchange the latest signed
        // direct-address hints after both stable endpoint identities have rebound.
        let account_id = joined.identity.account_id();
        let approver_identity = approver_network.identity().unwrap();
        let approver_binding = approver
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id,
                device_id: approver_identity.device_id(),
                device_generation: approver_identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        let joiner_binding = joiner
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id,
                device_id: joined.identity.device_id(),
                device_generation: joined.identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        approver
            .install_transport_binding(account_id, &joiner_binding)
            .unwrap();
        joiner
            .install_transport_binding(account_id, &approver_binding)
            .unwrap();
        approver_network.refresh_after_mutation().await.unwrap();
        joiner_network.refresh_after_mutation().await.unwrap();

        let mut approver_changes = approver.subscribe_account_state_changes();
        let mut joiner_changes = joiner.subscribe_account_state_changes();
        let device = approver.unlock_local_device_windows().unwrap();
        approver
            .profile_authoring()
            .set_text(
                device.signing_device(),
                ProfileTextUpdate {
                    display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
                    about: None,
                    status: None,
                },
                1,
            )
            .unwrap();

        let profile_sync = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let profile = joiner
                    .rebuild_account_view(joined.identity.account_id())
                    .unwrap()
                    .snapshot
                    .id_body
                    .profile;
                if profile
                    .as_ref()
                    .is_some_and(|profile| profile.display_name.as_str() == "Ada")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let approver_change =
            tokio::time::timeout(Duration::from_secs(30), approver_changes.recv());
        let joiner_change = tokio::time::timeout(Duration::from_secs(30), joiner_changes.recv());
        let (profile_sync, approver_change, joiner_change) =
            tokio::join!(profile_sync, approver_change, joiner_change);
        profile_sync.expect("profile must sync without a manual device-sync command");
        let approver_change = approver_change
            .expect("local profile change must publish account state")
            .unwrap();
        assert_eq!(approver_change.account_id(), account_id);
        let joiner_change = joiner_change
            .expect("synced profile change must publish account state")
            .unwrap();
        assert_eq!(joiner_change.account_id(), account_id);
        assert_account_changes_quiesce(&mut approver_changes, account_id).await;
        assert_account_changes_quiesce(&mut joiner_changes, account_id).await;

        joiner_network.shutdown().await.unwrap();
        approver_network.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("continuous account sync must not hang");
}

async fn assert_account_changes_quiesce(
    changes: &mut tokio::sync::broadcast::Receiver<hub_app::AccountStateChange>,
    account_id: hub_core::ids::AccountId,
) {
    loop {
        match tokio::time::timeout(Duration::from_millis(500), changes.recv()).await {
            Err(_) => return,
            Ok(Ok(change)) => assert_eq!(change.account_id(), account_id),
            Ok(Err(error)) => panic!("account state stream failed before quiescence: {error}"),
        }
    }
}
