#![cfg(windows)]

#[path = "support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture as _;

#[path = "support/pairing_match.rs"]
mod pairing_match;

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use hub_app::{
    AccountNetworkRefresh, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    AccountProtocolServer, DevicePairingError, DevicePairingProgress, HubApp,
    InitialVaultProtector, ManifestRefreshRetryRuntimeConfig, PairingApproverServer,
    PendingDevicePairing, PendingPairingRecovery, ProfileAvatarUpdate, ProfileUpdate,
    StateInvalidation, StateInvalidationScope,
};
use hub_core::pairing_code::decode_pairing_qr;
use hub_core::{
    codec::encode_canonical_body,
    domain::ProfileDisplayName,
    governance::GovernanceRefs,
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy, RootSigningKey,
    VaultRecordKind,
};
use hub_net::{EndpointConfig, EndpointMode, PairingClient, endpoint_addr_from_device_route};
use hub_store::{DeviceRouteSelector, LocalIdentityKind, PairingBootstrapStage, VaultKey};
use iroh::SecretKey;
use tokio::sync::broadcast::{Receiver, error::RecvError};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// A locally verified comparison for fixtures that drive C1 and C2 without a person.
fn confirmed_comparison(
    transcript: &hub_core::pairing::PairingPreAuthorizationTranscript,
) -> hub_app::ConfirmedPairingComparison {
    use hub_core::{
        pairing::{
            PairingComparisonCommit, PairingComparisonConfirm, derive_pairing_transcript_digest,
        },
        wire::{PairingComparisonCommitment, PairingConfirmationRole, PairingNonce, WireVersion},
    };
    let digest = derive_pairing_transcript_digest(transcript).unwrap();
    let approver_nonce = PairingNonce::from_bytes([0x61; 32]);
    let initiator_nonce = PairingNonce::from_bytes([0x62; 32]);
    let commit = PairingComparisonCommit {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: digest,
        commitment: PairingComparisonCommitment::from_bytes([0; 32]),
        approver_profile: None,
        ext: Default::default(),
    };
    let mut commit = commit;
    commit.commitment = hub_crypto::pairing::pairing_comparison_commitment(
        transcript.offer.session_id,
        digest,
        approver_nonce,
    );
    let exporter = hub_crypto::PairingExporterSecret::try_from_bytes([0x63; 32]).unwrap();
    let secret = hub_crypto::pairing::derive_pairing_comparison(
        &exporter,
        transcript,
        &commit,
        &initiator_nonce,
        &approver_nonce,
    )
    .unwrap();
    let confirm = PairingComparisonConfirm {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: digest,
        role: PairingConfirmationRole::INITIATOR,
        tag: secret
            .confirmation(PairingConfirmationRole::INITIATOR, transcript)
            .unwrap(),
        ext: Default::default(),
    };
    hub_app::ConfirmedPairingComparison::verify(&secret, transcript, &confirm).unwrap()
}

#[tokio::test]
async fn pending_pairing_cancel_shuts_down_without_installing_identity() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let pending = PendingDevicePairing::start(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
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
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = tokio::time::timeout(
            Duration::from_secs(10),
            PendingDevicePairing::start(
                Arc::clone(&joiner),
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            ),
        )
        .await
        .expect("joiner start")
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pairing_match::complete_matching(pending));

        let server = tokio::time::timeout(
            Duration::from_secs(20),
            PairingApproverServer::approve(
                Arc::clone(&approver),
                &qr,
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
                &pairing_match::MatchGate,
            ),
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
        let observed_now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let approver_identity = approver.store().local_identity().unwrap().unwrap();
        let approver_authority = approver
            .current_manifest_authority(report.identity.account_id())
            .unwrap()
            .governance()
            .authority_snapshot()
            .unwrap();
        let retained_joiner_route = approver
            .store()
            .device_routes()
            .selected_for_dial(
                &approver_authority,
                DeviceRouteSelector {
                    account_id: report.identity.account_id(),
                    device_id: report.identity.device_id(),
                    device_generation: report.identity.device_generation(),
                },
                observed_now_ms,
            )
            .expect("approver retains production joiner route");
        let joiner_destination = endpoint_addr_from_device_route(
            report.identity.iroh_endpoint_id(),
            Some(retained_joiner_route.route()),
        )
        .unwrap();
        let joiner_socket = qr.offer.direct_addresses.as_slice()[0]
            .as_str()
            .parse()
            .unwrap();
        assert!(
            joiner_destination
                .ip_addrs()
                .any(|address| *address == joiner_socket)
        );

        let joiner_authority = joiner
            .current_manifest_authority(report.identity.account_id())
            .unwrap()
            .governance()
            .authority_snapshot()
            .unwrap();
        let retained_approver_route = joiner
            .store()
            .device_routes()
            .selected_for_dial(
                &joiner_authority,
                DeviceRouteSelector {
                    account_id: approver_identity.account_id(),
                    device_id: approver_identity.device_id(),
                    device_generation: approver_identity.device_generation(),
                },
                observed_now_ms,
            )
            .expect("joiner retains production approver route");
        let approver_destination = endpoint_addr_from_device_route(
            approver_identity.iroh_endpoint_id(),
            Some(retained_approver_route.route()),
        )
        .unwrap();
        let server_addr = server.endpoint_addr();
        assert!(server_addr.ip_addrs().any(|server_socket| {
            approver_destination
                .ip_addrs()
                .any(|route_socket| route_socket == server_socket)
        }));

        let rebound = AccountProtocolServer::start(Arc::clone(&joiner), EndpointMode::LocalOnly)
            .await
            .unwrap();
        assert!(
            rebound
                .endpoint()
                .addr()
                .ip_addrs()
                .any(|address| *address == joiner_socket)
        );
        rebound.shutdown().await.unwrap();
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
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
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
        let pending = PendingDevicePairing::start(Arc::clone(&joiner), EndpointMode::LocalOnly, &hub_net::RelayChoice::Default)
            .await
            .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pairing_match::complete_matching(pending));
        let approval_started = Instant::now();
        let approval = tokio::time::timeout(
            Duration::from_secs(600),
            PairingApproverServer::approve(
                Arc::clone(&approver),
                &qr,
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
                &pairing_match::MatchGate,
            ),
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
        // Pairing already fetched the existing core. Author a real subsequent
        // revision so this assertion measures actual account-sync work rather
        // than forbidding the unchanged-heads skip optimization.
        let author = approver.unlock_local_device_windows().unwrap();
        approver.profile_authoring().set(author.signing_device(), hub_app::ProfileUpdate {
            display_name: hub_core::domain::ProfileDisplayName::new("After large pairing".to_owned()).unwrap(),
            about: None, status: None, avatar: hub_app::ProfileAvatarUpdate::Keep,
            banner: hub_app::ProfileBannerUpdate::Keep,
        }, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64).unwrap();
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
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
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

        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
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
            .request_authorization(
                confirmed_comparison(&transcript),
                approver_node.endpoint(),
                destination,
                transcript,
            )
            .await
            .unwrap();
        let prepared_authorization = approval.prepare_root_authorization(received).unwrap();
        let authorized = approval
            .authorize_with_root(
                approver.unlock_local_root_windows().unwrap(),
                prepared_authorization,
            )
            .unwrap()
            .0;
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

        // Abrupt interruption preserves recovery material; user cancellation disposes it.
        joiner_task.abort();
        let interrupted = tokio::time::timeout(Duration::from_secs(10), joiner_task)
            .await
            .expect("interrupted joiner owner must drain")
            .unwrap_err();
        assert!(interrupted.is_cancelled());
        drop(cancel);
        approver_node.shutdown().await;
        drop(joiner);

        let reopened = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match HubApp::open(Some(joiner_directory.path())) {
                    Ok(app) => break Arc::new(app),
                    Err(hub_store::StoreError::DataDirLocked(_)) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("interrupted pairing reopen failed: {error}"),
                }
            }
        })
        .await
        .expect("interrupted transport and store owners must release the directory");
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

        let recovery = PendingPairingRecovery::start(
            Arc::clone(&reopened),
            EndpointMode::LocalOnly,
            reopened
                .pairing_recovery_status()
                .unwrap()
                .unwrap()
                .session_id,
            &hub_net::RelayChoice::Default,
        )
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
async fn cancellation_after_bootstrap_discards_local_attempt_and_preserves_imports() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let old_session = pending.session_id();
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
            PairingApproverServer::approve(
                Arc::clone(&approver),
                &qr,
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
                &pairing_match::MatchGate,
            ),
        )
        .await
        .expect("approver attempt");
        let result = joiner_task.await.unwrap();
        assert!(matches!(result, Err(DevicePairingError::Cancelled)));
        assert!(joiner.store().local_identity().unwrap().is_none());
        let server = approver_result.unwrap();
        let account_id = server.report().account_id;
        let manifest_id = server.report().manifest_id;
        let frontier = joiner.store().governance().frontier(account_id).unwrap();
        assert!(!frontier.is_empty());
        let manifest = joiner
            .store()
            .manifests()
            .get(account_id, manifest_id)
            .unwrap()
            .unwrap();
        assert!(joiner.store().pending_paired_identity().unwrap().is_none());
        assert!(joiner.store().current_pairing_attempt().unwrap().is_none());
        drop(joiner);

        let reopened = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        assert!(reopened.store().local_identity().unwrap().is_none());
        assert!(
            reopened
                .store()
                .pending_paired_identity()
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .store()
                .current_pairing_attempt()
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .store()
                .pairing_catch_up()
                .get(account_id)
                .unwrap()
                .is_none()
        );
        for file in [
            "paired-identity.pending",
            "paired-identity.pending.tmp",
            "pairing-attempt.current",
            "pairing-attempt.current.tmp",
        ] {
            assert!(!joiner_directory.path().join(file).exists());
        }
        assert_eq!(
            std::fs::read_dir(joiner_directory.path().join("vault"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            reopened.store().governance().frontier(account_id).unwrap(),
            frontier
        );
        assert_eq!(
            reopened
                .store()
                .manifests()
                .get(account_id, manifest_id)
                .unwrap(),
            Some(manifest)
        );
        for operation in &frontier {
            assert!(
                reopened
                    .store()
                    .governance()
                    .get(account_id, *operation)
                    .unwrap()
                    .is_some()
            );
        }
        let retry = PendingDevicePairing::start(
            Arc::clone(&reopened),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        assert_ne!(retry.session_id(), old_session);
        assert!(matches!(
            retry.complete_until(async {}, |_| {}).await,
            Err(DevicePairingError::Cancelled)
        ));
        assert!(
            reopened
                .store()
                .current_pairing_attempt()
                .unwrap()
                .is_none()
        );
        assert!(reopened.store().local_identity().unwrap().is_none());
        server.shutdown().await.unwrap();
    })
    .await
    .expect("cancelled pairing disposal and retry must not hang");
}

#[tokio::test]
async fn account_network_approves_pairing_without_changing_endpoint_identity() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[91; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mut supervisor =
            AccountNetworkSupervisor::start(Arc::clone(&approver), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let endpoint_before = supervisor.endpoint_addr().unwrap().id;

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pairing_match::complete_matching(pending));

        let approved = supervisor
            .approve_pairing(&qr, &pairing_match::MatchGate)
            .await
            .unwrap();
        // R-PAIR-4: a new sibling is carried in place, never by a restart.
        let AccountNetworkRefresh::AuthorityApplied {
            current_manifest_id,
            ..
        } = approved.network_refresh
        else {
            panic!(
                "device authorization is carried in place: {:?}",
                approved.network_refresh
            );
        };
        // The delivery report identifies the immutable pending-era install;
        // the reconciled runtime identifies the subsequently accepted ACT.
        let installed = joiner
            .store()
            .pairing_bootstraps()
            .get(approved.bootstrap.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            installed.bundle.manifest.decode().unwrap().manifest_id,
            approved.bootstrap.manifest_id
        );
        assert_eq!(
            installed.bundle.authorization_operation_id,
            approved.bootstrap.authorization_operation_id
        );
        assert_eq!(
            installed
                .bundle
                .authorization_operation
                .unsigned
                .id_body
                .action_schema_version,
            2
        );
        assert!(
            installed
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .all(|entry| entry.device_id != qr.offer.initiator_device_id)
        );
        let target = installed.bundle.authorized_target().unwrap();
        assert_eq!(target.signing_public_key, qr.offer.signing_public_key);
        assert_eq!(target.encryption_public_key, qr.offer.encryption_public_key);
        assert_eq!(target.iroh_endpoint_id, qr.offer.initiator_endpoint_id);
        let original_hash =
            hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&installed.bundle).unwrap();
        let authority = approver
            .current_manifest_authority(approved.bootstrap.account_id)
            .unwrap();
        assert_eq!(authority.manifest().manifest_id, current_manifest_id);
        assert_eq!(
            supervisor.authority_manifest_id(),
            Some(current_manifest_id)
        );
        assert_ne!(approved.bootstrap.manifest_id, current_manifest_id);
        let generation = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == approved.bootstrap.device_id)
            .unwrap()
            .generations
            .last()
            .unwrap();
        assert!(generation.active);
        assert!(!generation.pending);
        assert_eq!(
            generation.selected_authorization_id,
            Some(approved.bootstrap.authorization_operation_id)
        );
        let activation_id = generation.activation_id.unwrap();
        let activation = approver
            .store()
            .governance()
            .get(approved.bootstrap.account_id, activation_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            joiner
                .store()
                .governance()
                .get(approved.bootstrap.account_id, activation_id)
                .unwrap(),
            Some(activation.clone())
        );
        let payload = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceActivatedPayload,
        >(activation.unsigned.id_body.action_payload.as_slice())
        .unwrap();
        assert_eq!(
            payload.authorization_op_id,
            approved.bootstrap.authorization_operation_id
        );
        assert_eq!(payload.bootstrap_hash, original_hash);
        assert_eq!(
            approver
                .prepared_local_hub_card(hub_core::time::unix_now_ms().unwrap())
                .unwrap()
                .unwrap()
                .card()
                .unsigned
                .manifest_id,
            current_manifest_id
        );
        assert_eq!(supervisor.restart_count(), 0);
        assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint_before);

        let joined = joiner_task.await.unwrap().unwrap();
        assert_eq!(joined.identity.kind(), LocalIdentityKind::Paired);
        assert_eq!(joined.identity.account_id(), approved.bootstrap.account_id);
        assert_eq!(joined.identity.device_id(), approved.bootstrap.device_id);
        assert_eq!(
            joined.identity.device_generation(),
            approved.bootstrap.device_generation
        );
        assert_eq!(joined.catch_up.ready.ready_manifest_id, current_manifest_id);
        assert_eq!(
            joined.catch_up.ready.writer_authority.manifest_id(),
            Some(current_manifest_id)
        );
        assert_eq!(
            joiner
                .current_manifest_authority(approved.bootstrap.account_id)
                .unwrap()
                .manifest(),
            authority.manifest()
        );
        let finished = joiner
            .store()
            .pairing_bootstraps()
            .get(approved.bootstrap.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(finished.bundle, installed.bundle);
        assert_eq!(
            hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&finished.bundle).unwrap(),
            original_hash
        );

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
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[93; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let mut approver_network =
            AccountNetworkSupervisor::start(Arc::clone(&approver), EndpointMode::LocalOnly)
                .await
                .unwrap();

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pairing_match::complete_matching(pending));
        approver_network
            .approve_pairing(&qr, &pairing_match::MatchGate)
            .await
            .unwrap();
        let joined = joiner_task.await.unwrap().unwrap();
        let approver_identity = approver_network.identity().unwrap();

        let device = approver.unlock_local_device_windows().unwrap();
        approver
            .profile_authoring()
            .set(
                device.signing_device(),
                ProfileUpdate {
                    display_name: ProfileDisplayName::new("After Pairing".to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: hub_app::ProfileBannerUpdate::Keep,
                },
                1,
            )
            .unwrap();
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

        joiner_node.shutdown().await;
        approver_network.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("paired joiner account pull must not hang");
}

/// Whether `event`, from a `HubApp::subscribe_state_invalidations`
/// receiver, has the desktop refresh `account_id`'s network, as its
/// `invalidation.rs` does: it names the account's network routes, or
/// invalidations were lost.
fn asks_network_refresh(
    event: &Result<StateInvalidation, RecvError>,
    account_id: AccountId,
) -> bool {
    match event {
        Ok(event) => {
            event.account_id == account_id
                && event
                    .scopes
                    .as_slice()
                    .iter()
                    .any(|scope| matches!(scope, StateInvalidationScope::NetworkRoutes))
        }
        Err(RecvError::Lagged(_)) => true,
        Err(RecvError::Closed) => false,
    }
}

/// Refreshes each device's network whenever its own invalidations ask for
/// it ([`asks_network_refresh`]), as the desktop does, until `until`, and
/// returns how many refreshes the approver's and the joiner's ran.
async fn refresh_like_the_desktop(
    approver: &mut AccountNetworkSupervisor,
    approver_events: &mut Receiver<StateInvalidation>,
    joiner: &mut AccountNetworkSupervisor,
    joiner_events: &mut Receiver<StateInvalidation>,
    account_id: AccountId,
    until: tokio::time::Instant,
) -> (usize, usize) {
    let (mut approver_refreshes, mut joiner_refreshes) = (0, 0);
    let (mut approver_closed, mut joiner_closed) = (false, false);
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return (approver_refreshes, joiner_refreshes),
            event = approver_events.recv(), if !approver_closed => {
                approver_closed = matches!(event, Err(RecvError::Closed));
                if asks_network_refresh(&event, account_id) {
                    approver.refresh_after_mutation().await.expect("refresh the approver");
                    approver_refreshes += 1;
                }
            }
            event = joiner_events.recv(), if !joiner_closed => {
                joiner_closed = matches!(event, Err(RecvError::Closed));
                if asks_network_refresh(&event, account_id) {
                    joiner.refresh_after_mutation().await.expect("refresh the joiner");
                    joiner_refreshes += 1;
                }
            }
        }
    }
}

/// Test round 1, T1 (two devices of one account knocked each other off from
/// the moment the second one paired): pairing restarts neither network
/// (R-PAIR-4: the approver carries the new sibling in place), and once the
/// first seconds settle
/// neither device's network is refreshed again. Each device used to refresh
/// its manifest from the other on every refresh interval, adopt the other's
/// HubCard, replace it with its own at once and tell the network its routes
/// changed -- which the desktop answers with a refresh, showing the network
/// as starting -- without end. A short manifest refresh interval shows such
/// a loop within seconds.
#[tokio::test]
async fn paired_devices_settle_without_network_refresh_loops_or_restarts() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[95; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let config = AccountNetworkRuntimeConfig {
            manifest_refresh: ManifestRefreshRetryRuntimeConfig::new(Duration::from_millis(100))
                .unwrap(),
            ..AccountNetworkRuntimeConfig::default()
        };
        let mut approver_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&approver),
            EndpointMode::LocalOnly,
            config.clone(),
        )
        .await
        .unwrap();

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pairing_match::complete_matching(pending));
        approver_network
            .approve_pairing(&qr, &pairing_match::MatchGate)
            .await
            .unwrap();
        let joined = joiner_task.await.unwrap().unwrap();
        assert_eq!(approver_network.restart_count(), 0);

        let account_id = joined.identity.account_id();
        let mut approver_events = approver.subscribe_state_invalidations();
        let mut joiner_events = joiner.subscribe_state_invalidations();
        let mut joiner_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            config,
        )
        .await
        .unwrap();

        let settling = tokio::time::Instant::now() + Duration::from_secs(5);
        refresh_like_the_desktop(
            &mut approver_network,
            &mut approver_events,
            &mut joiner_network,
            &mut joiner_events,
            account_id,
            settling,
        )
        .await;
        let settled = tokio::time::Instant::now() + Duration::from_secs(5);
        let (approver_refreshes, joiner_refreshes) = refresh_like_the_desktop(
            &mut approver_network,
            &mut approver_events,
            &mut joiner_network,
            &mut joiner_events,
            account_id,
            settled,
        )
        .await;
        assert!(
            approver_refreshes <= 1 && joiner_refreshes <= 1,
            "the settled devices' networks kept being refreshed: {approver_refreshes} on the \
             approver, {joiner_refreshes} on the joiner in five seconds"
        );
        assert_eq!(approver_network.restart_count(), 0);
        assert_eq!(joiner_network.restart_count(), 0);

        joiner_network.shutdown().await.unwrap();
        approver_network.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("paired devices' networks must settle without hanging");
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
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(endpoint_bytes),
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
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(
                &(governance.authority_snapshot().unwrap().manifest().clone()),
            )
            .expect("canonical manifest fixture"),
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
