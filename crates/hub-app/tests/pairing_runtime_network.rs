#![cfg(windows)]

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use hub_app::{
    AccountNetworkRefresh, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    AccountProtocolServer, AccountSyncRuntimeConfig, DefaultMailboxRoute, DevicePairingError,
    DevicePairingProgress, HubApp, InitialVaultProtector, PairingApproverServer,
    PendingDevicePairing, PendingPairingRecovery, ProfileTextUpdate,
};
use hub_core::pairing_code::decode_pairing_qr;
use hub_core::{
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    domain::ProfileDisplayName,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    ids::{DeviceId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, RelayUrls,
        TransportBindingUnsigned,
    },
    room::{RoomLimitProfile, RoomVisibility},
    wire::{ContactState, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy, RootSigningKey,
    VaultRecordKind,
};
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBody, FriendRequestClient, PairingClient,
};
use hub_store::{
    LocalIdentityKind, PairingBootstrapStage, RelationshipDocumentDescriptor,
    TransportBindingSelector, VaultKey,
};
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
async fn pairing_over_512_operations_completes_and_account_syncs() {
    tokio::time::timeout(Duration::from_secs(900), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        grow_governance_to_operation_count(&approver, &root, 513);
        assert!(
            approver
                .current_manifest_authority(root.account_id())
                .unwrap()
                .inline_manifest_proof()
                .is_none()
        );

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pending.complete());
        let approval_started = Instant::now();
        let approval = tokio::time::timeout(
            Duration::from_secs(600),
            PairingApproverServer::approve(Arc::clone(&approver), &qr, EndpointMode::LocalOnly),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "over-512 pairing approval timed out after {:?}",
                approval_started.elapsed()
            )
        });
        if let Err(approver_error) = &approval {
            let joiner_diagnostic = if joiner_task.is_finished() {
                match joiner_task.await {
                    Ok(joiner_result) => format!("finished: {joiner_result:?}"),
                    Err(joiner_error) => format!("finished task error: {joiner_error:?}"),
                }
            } else {
                "pending".to_owned()
            };
            panic!(
                "over-512 pairing approval failed: {approver_error:?}; joiner task: {joiner_diagnostic}"
            );
        }
        let server = approval.unwrap();
        eprintln!(
            "over-512 pairing approval: {:?}",
            approval_started.elapsed()
        );
        let joiner_started = Instant::now();
        let joined = tokio::time::timeout(Duration::from_secs(120), joiner_task)
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "over-512 joiner catch-up timed out after {:?}",
                    joiner_started.elapsed()
                )
            })
            .unwrap()
            .unwrap();
        let peer = approver
            .current_manifest_authority(joined.identity.account_id())
            .unwrap()
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id != joined.identity.device_id())
            .unwrap()
            .clone();
        let node = joiner
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let sync_started = Instant::now();
        let report = tokio::time::timeout(
            Duration::from_secs(120),
            joiner.account_sync().sync_peer(
                &node,
                server.endpoint_addr(),
                peer.device_id,
                peer.device_generation,
                &mut OsEntropy,
            ),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "over-512 account sync timed out after {:?}",
                sync_started.elapsed()
            )
        })
        .unwrap();
        eprintln!("over-512 account sync: {:?}", sync_started.elapsed());
        assert_eq!(report.peer_device_id, peer.device_id);
        assert_eq!(report.peer_device_generation, peer.device_generation);
        assert!(!report.documents.is_empty());
        node.shutdown().await;
        server.shutdown().await.unwrap();
    })
    .await
    .expect("over-512 pairing and account sync must not hang");
}

#[tokio::test]
async fn inline_to_paged_authorization_restart_recovers_and_finalizes_device_only_identity() {
    tokio::time::timeout(Duration::from_secs(350), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let inline_count = grow_governance_to_inline_operation_count(&approver, &root);
        let pre_authorization = approver
            .current_manifest_authority(root.account_id())
            .unwrap();
        assert!(pre_authorization.inline_manifest_proof().is_some());
        eprintln!("inline authority operation count: {inline_count}");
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
        assert!(prepared.authority_pages().is_empty());
        let transcript = prepared.transcript().clone();
        let destination = prepared.destination();
        PairingClient::new()
            .confirm_with_authority_pages(
                approver_node.endpoint(),
                destination.clone(),
                &transcript,
                prepared.authority_pages(),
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
        let post_authorization = approver.current_manifest_authority(account_id).unwrap();
        assert_eq!(post_authorization.operations().len(), inline_count + 1);
        assert!(post_authorization.inline_manifest_proof().is_none());
        approver.activate_local_account().unwrap().unwrap();

        let pending_identity = joiner.store().pending_paired_identity().unwrap().unwrap();
        assert_eq!(pending_identity.account_id(), account_id);
        assert_eq!(pending_identity.device_id(), joined_device_id);
        assert_eq!(
            pending_identity.verified_approver_manifest(),
            Some(pre_authorization.manifest())
        );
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
        assert_eq!(
            reopened
                .store()
                .pending_paired_identity()
                .unwrap()
                .unwrap()
                .verified_approver_manifest(),
            Some(pre_authorization.manifest())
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
async fn paired_joiner_pulls_later_account_change_without_manual_route_exchange() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[93; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let mut approver_network = AccountNetworkSupervisor::start(
            Arc::clone(&approver),
            EndpointMode::LocalOnly,
            mailbox_route,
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
        let approver_identity = approver_network.identity().unwrap();

        let device = approver.unlock_local_device_windows().unwrap();
        approver
            .profile_authoring()
            .set_text(
                device.signing_device(),
                ProfileTextUpdate {
                    display_name: ProfileDisplayName::new("After Pairing".to_owned()).unwrap(),
                    about: None,
                    status: None,
                },
                1,
            )
            .unwrap();
        let created = approver
            .rooms()
            .create_room(
                device.signing_device(),
                hub_app::RoomCreate {
                    idempotency_key: [0x93; 32],
                    name: "Paired recovery".to_owned(),
                    visibility: RoomVisibility::UNLISTED,
                    join_policy: hub_core::room::RoomJoinPolicy::APPROVAL_REQUIRED,
                    limits: RoomLimitProfile {
                        max_channels: 8,
                        max_categories: 8,
                        segment_max_operations: 128,
                        segment_max_bytes: RoomLimitProfile::MIN_SEGMENT_BYTES,
                    },
                },
                2,
            )
            .await
            .unwrap();
        assert!(
            approver
                .rebuild_account_view(joined.identity.account_id())
                .unwrap()
                .snapshot
                .id_body
                .created_rooms
                .as_slice()
                .iter()
                .any(|room| room.room_id == created.room_id),
            "room creation must durably publish creator recovery metadata"
        );
        let joiner_node = joiner
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let destination = joiner
            .account_sync()
            .destination(
                approver_identity.device_id(),
                approver_identity.device_generation(),
            )
            .unwrap();
        joiner
            .account_sync()
            .sync_peer(
                &joiner_node,
                destination,
                approver_identity.device_id(),
                approver_identity.device_generation(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let profile = joiner
            .rebuild_account_view(joined.identity.account_id())
            .unwrap()
            .snapshot
            .id_body
            .profile
            .unwrap();
        assert_eq!(profile.display_name.as_str(), "After Pairing");
        assert!(
            joiner
                .rebuild_account_view(joined.identity.account_id())
                .unwrap()
                .snapshot
                .id_body
                .created_rooms
                .as_slice()
                .iter()
                .any(|room| room.room_id == created.room_id),
            "paired joiner must sync creator recovery metadata"
        );

        joiner_node.shutdown().await;
        approver_network.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("paired joiner account pull must not hang");
}

#[tokio::test]
async fn paired_joiner_syncs_friendship_created_after_pairing() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let owner_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let sender_directory = tempfile::tempdir().unwrap();
        let owner = Arc::new(HubApp::open(Some(owner_directory.path())).unwrap());
        owner
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[95; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let config = AccountNetworkRuntimeConfig {
            account_sync: AccountSyncRuntimeConfig::new(
                Duration::from_millis(100),
                Duration::from_secs(10),
            )
            .unwrap(),
            ..AccountNetworkRuntimeConfig::default()
        };
        let mut owner_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&owner),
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
        owner_network.approve_pairing(&qr).await.unwrap();
        let joined = joiner_task.await.unwrap().unwrap();
        let sender = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
        sender
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let sender_server = AccountProtocolServer::start_with_mailbox_route(
            Arc::clone(&sender),
            EndpointMode::LocalOnly,
            &mailbox_route,
        )
        .await
        .unwrap();
        let owner_identity = owner_network.identity().unwrap();
        let owner_account = owner_identity.account_id();
        let sender_account = sender_server.identity().account_id();
        let authored = sender
            .friend_authoring()
            .request(
                sender_server.shared_signing_device(),
                sender.current_manifest_proof(sender_account).unwrap(),
                sender
                    .prepared_local_hub_card(10_000)
                    .unwrap()
                    .unwrap()
                    .card(),
                owner
                    .prepared_local_hub_card(10_000)
                    .unwrap()
                    .unwrap()
                    .card(),
                FriendDisplayName::new("Post pairing friend".to_owned()).unwrap(),
                None,
                1_000,
                &mut OsEntropy,
            )
            .unwrap();
        FriendRequestClient::new()
            .send_with_authority_pages(
                sender_server.endpoint(),
                owner_network.endpoint_addr().unwrap(),
                &FriendControlBody::Request(authored.request.clone()),
                &authored.authority_pages,
            )
            .await
            .unwrap();
        let owner_device = owner.unlock_local_device_windows().unwrap();
        owner
            .friend_authoring()
            .accept(
                owner_device.signing_device(),
                owner.current_manifest_proof(owner_account).unwrap(),
                owner
                    .prepared_local_hub_card(2_000)
                    .unwrap()
                    .unwrap()
                    .card(),
                sender_account,
                authored.request_id,
                2_000,
                &mut OsEntropy,
            )
            .unwrap();
        assert!(
            owner
                .rebuild_account_view(owner_account)
                .unwrap()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| contact.peer_account == sender_account
                    && contact.state == ContactState::ACCEPTED)
        );
        let AccountNetworkRefresh::Reconciled(reconciled) =
            owner_network.refresh_after_mutation().await.unwrap()
        else {
            panic!("friendship mutation must preserve paired account authority");
        };
        assert_eq!(reconciled.routes.static_contact_route_candidates, 1);
        assert_eq!(
            reconciled
                .routes
                .static_same_account_device_route_candidates,
            1
        );
        assert_eq!(reconciled.routes.joined_space_peer_routes, 2);

        let joiner_node = joiner
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let relationship = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account,
            peer_account: sender_account,
            generation: 1,
        })
        .unwrap();
        let joiner_device = joiner_node.shared_signing_device();
        let error = hub_app::sync::DeviceSyncClient::new(
            hub_app::sync::DeviceSyncRuntimeConfig::production(),
        )
        .sync_relationship_document(
            &joiner,
            joiner_node.endpoint(),
            hub_app::sync::DeviceSyncTarget::new(
                owner_identity.device_id(),
                owner_identity.device_generation(),
                owner_network.endpoint_addr().unwrap(),
            )
            .unwrap(),
            joiner_device.as_ref(),
            relationship.clone(),
        )
        .await
        .expect_err("peer-authored relationship lane needs verified peer governance");
        assert!(
            error
                .to_string()
                .contains("synced relationship evidence has no authority for a peer-authored lane")
        );
        assert!(
            joiner
                .store()
                .documents()
                .get_relationship(&relationship)
                .unwrap()
                .is_none()
        );
        joiner_node.shutdown().await;
        owner_network.shutdown().await.unwrap();

        let owner_server = AccountProtocolServer::start_with_mailbox_route(
            Arc::clone(&owner),
            EndpointMode::LocalOnly,
            &mailbox_route,
        )
        .await
        .unwrap();
        let serving_owner_identity = owner_server.identity();

        let mut joiner_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            mailbox_route.clone(),
            config,
        )
        .await
        .unwrap();

        // LocalOnly has no EndpointId discovery. Exchange the latest signed direct-address
        // hints after the joiner's stable endpoint identity has rebound.
        let owner_binding = owner
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: owner_account,
                device_id: serving_owner_identity.device_id(),
                device_generation: serving_owner_identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        let joiner_binding = joiner
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: owner_account,
                device_id: joined.identity.device_id(),
                device_generation: joined.identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        owner
            .install_transport_binding(owner_account, &joiner_binding)
            .unwrap();
        joiner
            .install_transport_binding(owner_account, &owner_binding)
            .unwrap();
        joiner_network.refresh_after_mutation().await.unwrap();

        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let accepted = joiner
                    .rebuild_account_view(joined.identity.account_id())
                    .unwrap()
                    .snapshot
                    .id_body
                    .contacts
                    .as_slice()
                    .iter()
                    .any(|contact| {
                        contact.peer_account == sender_account
                            && contact.state == ContactState::ACCEPTED
                    });
                if accepted {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("background account sync must project the accepted contact");

        joiner_network.shutdown().await.unwrap();
        sender_server.shutdown().await.unwrap();
        owner_server.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("post-pair friendship sync must not hang");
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
                Duration::from_secs(10),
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

        let joiner_mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[94; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let joiner_mailbox_fallback =
            DefaultMailboxRoute::from_endpoint_addr(joiner_mailbox.addr()).unwrap();

        let mut joiner_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            joiner_mailbox_fallback,
            config,
        )
        .await
        .unwrap();
        let account_id = joined.identity.account_id();
        let approver_route = approver
            .store()
            .hub_cards()
            .local_route_card(account_id)
            .unwrap()
            .unwrap();
        let joiner_route = joiner
            .store()
            .hub_cards()
            .local_route_card(account_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            joiner_route.unsigned.rotation_epoch,
            approver_route.unsigned.rotation_epoch
        );
        assert_eq!(
            joiner_route.unsigned.mailbox_service_endpoint_id,
            approver_route.unsigned.mailbox_service_endpoint_id,
            "paired device fallback must not rotate the account mailbox route"
        );
        assert_eq!(
            approver_network.route_report().unwrap().account_sync_routes,
            1
        );
        assert_eq!(
            joiner_network.route_report().unwrap().account_sync_routes,
            1
        );
        assert_eq!(
            approver_network
                .route_report()
                .unwrap()
                .joined_space_peer_routes,
            1
        );
        assert_eq!(
            joiner_network
                .route_report()
                .unwrap()
                .joined_space_peer_routes,
            1
        );

        // LocalOnly intentionally has no EndpointId discovery. Exchange the latest signed
        // direct-address hints after both stable endpoint identities have rebound.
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
        let approver_view_of_joiner = approver
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id,
                device_id: joined.identity.device_id(),
                device_generation: joined.identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        let joiner_view_of_approver = joiner
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id,
                device_id: approver_identity.device_id(),
                device_generation: approver_identity.device_generation(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            approver_view_of_joiner, joiner_binding,
            "approver must retain the joiner's stable signed route after pairing"
        );
        assert_eq!(
            joiner_view_of_approver, approver_binding,
            "joiner must retain the approver's stable signed route after pairing"
        );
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
        joiner_mailbox.close().await;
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

fn grow_governance_to_operation_count(app: &HubApp, root: &RootSigningKey, target: usize) {
    let account_id = root.account_id();
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mut operations = authority.operations().to_vec();
    let mut frontier = authority
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let mut logical_height = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap_or(0)
        + 1;
    let mut entropy = CounterEntropy { next: 1 };
    while operations.len() < target {
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let device_id = device.device_id();
        let mut endpoint_bytes = [0_u8; 32];
        endpoint_bytes[..8].copy_from_slice(&(operations.len() as u64).to_le_bytes());
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id,
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(endpoint_bytes),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorize = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([9; 32]),
                GovernanceRefs::new(frontier.clone()).unwrap(),
                logical_height,
            )
            .unwrap();
        frontier = vec![authorize.unsigned.governance_op_id];
        logical_height += 1;
        operations.push(authorize);
        if operations.len() == target {
            break;
        }
        let revoke = root
            .revoke_device(
                device_id,
                1,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                logical_height,
            )
            .unwrap();
        frontier = vec![revoke.unsigned.governance_op_id];
        logical_height += 1;
        operations.push(revoke);
    }
    let reduced = hub_viewbase::validate_complete_governance(account_id, &operations).unwrap();
    assert_eq!(reduced.reduction().accepted.len(), target);
    assert!(reduced.reduction().rejected.is_empty());
    let expected_manifest = reduced.authority_snapshot().unwrap().manifest().clone();
    app.store()
        .governance()
        .merge_closure(&operations, &frontier)
        .unwrap();
    app.rebuild_current_account_authority(account_id).unwrap();
    let authority = app.current_manifest_authority(account_id).unwrap();
    assert_eq!(authority.operations().len(), target);
    assert_eq!(authority.commitment().operation_count, target as u32);
    assert_eq!(authority.manifest(), &expected_manifest);
}

fn grow_governance_to_inline_operation_count(app: &HubApp, root: &RootSigningKey) -> usize {
    let account_id = root.account_id();
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mut operations = authority.operations().to_vec();
    let mut frontier = authority
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let mut height = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap_or(0)
        + 1;
    while operations.len() < hub_core::limits::MANIFEST_PROOF_OPERATIONS {
        let revoke = root
            .revoke_device(
                DeviceId::from_bytes([0xd7; 32]),
                1,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height,
            )
            .unwrap();
        frontier = vec![revoke.unsigned.governance_op_id];
        height += 1;
        operations.push(revoke);
    }
    let prefix_fits = |count: usize| {
        let mut candidate = operations[..count].to_vec();
        candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let governance =
            hub_viewbase::validate_complete_governance(account_id, &candidate).unwrap();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: governance.authority_snapshot().unwrap().manifest().clone(),
            governance_operations: GovernanceProofOperations::new(candidate).unwrap(),
            checkpoint: None,
        };
        encode_canonical_body(&proof).is_ok()
    };
    let mut low = authority.operations().len();
    let mut high = operations.len();
    while low < high {
        let midpoint = low + (high - low).div_ceil(2);
        if prefix_fits(midpoint) {
            low = midpoint;
        } else {
            high = midpoint - 1;
        }
    }
    let selected = low;
    assert!(selected < hub_core::limits::MANIFEST_PROOF_OPERATIONS);
    assert!(!prefix_fits(selected + 1));
    let mut operations = operations[..selected].to_vec();
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let frontier = hub_viewbase::validate_complete_governance(account_id, &operations)
        .unwrap()
        .reduction()
        .governance_heads
        .clone();
    app.store()
        .governance()
        .merge_closure(&operations, &frontier)
        .unwrap();
    app.rebuild_current_account_authority(account_id).unwrap();
    let authority = app.current_manifest_authority(account_id).unwrap();
    assert_eq!(authority.operations().len(), selected);
    assert_eq!(authority.commitment().operation_count, selected as u32);
    assert_eq!(
        authority.manifest().id_body.governance_heads.as_slice(),
        frontier.as_slice()
    );
    assert!(authority.inline_manifest_proof().is_some());
    selected
}

struct CounterEntropy {
    next: u64,
}

impl EntropySource for CounterEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(0);
        destination[..8].copy_from_slice(&self.next.to_le_bytes());
        self.next += 1;
        Ok(())
    }
}
