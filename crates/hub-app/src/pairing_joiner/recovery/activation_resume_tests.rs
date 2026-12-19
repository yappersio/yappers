//! A real installed-ACT restart still performs recovery and retains its original install.

use std::{sync::Arc, time::Duration};

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceActivatedPayload, GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    pairing::PairingQrPayload,
    pairing_code::decode_pairing_qr,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{EndpointConfig, EndpointMode, IrohEndpoint, PairingClient};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;

use super::PendingPairingRecovery;
use crate::{AccountProtocolServer, HubApp, InitialVaultProtector, PendingDevicePairing};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// The joiner of a pairing whose approver authorized it and serves recovery, interrupted
/// before the approver delivered its bootstrap.
struct AuthorizedTarget {
    _source_directory: tempfile::TempDir,
    target_directory: tempfile::TempDir,
    source: Arc<HubApp>,
    target: Arc<HubApp>,
    account_id: AccountId,
    qr: PairingQrPayload,
    server: AccountProtocolServer,
    mailbox: IrohEndpoint,
}

async fn staged_target(authorize: bool) -> AuthorizedTarget {
    let source_directory = tempfile::tempdir().unwrap();
    let target_directory = tempfile::tempdir().unwrap();
    let source = Arc::new(HubApp::open(Some(source_directory.path())).unwrap());
    source
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
        .unwrap();
    let account_id = source
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let target = Arc::new(HubApp::open(Some(target_directory.path())).unwrap());
    let pending = PendingDevicePairing::start(
        Arc::clone(&target),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let qr = decode_pairing_qr(pending.pairing_code().expect("forward pairing code")).unwrap();
    // The source below confirms the comparison out of band (`confirmed_for_test`).
    pending.auto_match_comparisons_for_test();
    let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[0x5e; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let node = source
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    node.prepare_local_hub_card(&source, hub_core::time::unix_now_ms().unwrap())
        .unwrap();
    let prepared = source
        .prepare_pairing_transcript(
            &node,
            &qr,
            hub_core::time::unix_now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    PairingClient::new()
        .confirm_with_authority_pages(
            node.endpoint(),
            prepared.destination(),
            prepared.transcript(),
            prepared.authority_pages(),
            &qr.session_secret,
            node.shared_signing_device().encryption_key(),
            &mut OsEntropy,
        )
        .await
        .unwrap();
    let approval = source.pairing_approval();
    let received = approval
        .request_authorization(
            crate::pairing_comparison::confirmed_for_test(),
            node.endpoint(),
            prepared.destination(),
            prepared.transcript().clone(),
        )
        .await
        .unwrap();
    if authorize {
        let ceremony = approval.prepare_root_authorization(received).unwrap();
        let authorized = approval
            .authorize_with_root(source.unlock_local_root_windows().unwrap(), ceremony)
            .unwrap()
            .0;
        assert_eq!(authorized.device_id(), qr.offer.initiator_device_id);
        source.activate_local_account().unwrap().unwrap();
    }
    joiner_task.abort();
    assert!(joiner_task.await.unwrap_err().is_cancelled());
    node.shutdown().await;
    let target = if authorize {
        target
    } else {
        // Reopen from the staged journal, with no process-local pairing state.
        drop(target);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match HubApp::open(Some(target_directory.path())) {
                    Ok(app) => break Arc::new(app),
                    Err(hub_store::StoreError::DataDirLocked(_)) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("the interrupted target must reopen: {error}"),
                }
            }
        })
        .await
        .expect("the interrupted target releases its store")
    };
    let server = AccountProtocolServer::start(Arc::clone(&source), EndpointMode::LocalOnly)
        .await
        .unwrap();
    AuthorizedTarget {
        _source_directory: source_directory,
        target_directory,
        source,
        target,
        account_id,
        qr,
        server,
        mailbox,
    }
}

#[tokio::test]
async fn installed_activation_restart_recovers_with_current_source_publication_and_original_install()
 {
    tokio::time::timeout(Duration::from_secs(120), async {
        let AuthorizedTarget {
            _source_directory,
            target_directory,
            source,
            target,
            account_id,
            qr,
            server,
            mailbox,
        } = staged_target(true).await;
        let previous_card = source
            .prepared_local_hub_card(hub_core::time::unix_now_ms().unwrap())
            .unwrap()
            .unwrap()
            .card()
            .clone();
        let recovery = PendingPairingRecovery::start(
            Arc::clone(&target),
            EndpointMode::LocalOnly,
            qr.offer.session_id,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        assert!(!recovery.activation_acknowledged);
        recovery.recover_bootstrap().await.unwrap();
        // Interrupt after real installation, self activation and its successful ACK,
        // before catch-up and identity publication. The volatile ACK is not persisted.
        let original = target
            .store()
            .pairing_bootstraps()
            .get(account_id)
            .unwrap()
            .unwrap()
            .bundle;
        let original_hash =
            hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&original).unwrap();
        let authority = source.current_manifest_authority(account_id).unwrap();
        assert_ne!(
            authority.manifest().manifest_id,
            original.manifest.decode().unwrap().manifest_id
        );
        let generation = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == qr.offer.initiator_device_id)
            .unwrap()
            .generations
            .last()
            .unwrap();
        assert!(generation.active);
        assert_eq!(
            generation.selected_authorization_id,
            Some(original.authorization_operation_id)
        );
        let activation_id = generation.activation_id.unwrap();
        let activation = source
            .store()
            .governance()
            .get(account_id, activation_id)
            .unwrap()
            .unwrap();
        let payload: DeviceActivatedPayload =
            decode_canonical_body(activation.unsigned.id_body.action_payload.as_slice()).unwrap();
        assert_eq!(payload.bootstrap_hash, original_hash);
        let current_card = source
            .prepared_local_hub_card(hub_core::time::unix_now_ms().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(
            current_card.card().unsigned.manifest_id,
            authority.manifest().manifest_id
        );

        assert_eq!(
            current_card.card().unsigned.rotation_epoch,
            previous_card.unsigned.rotation_epoch
        );

        let frontier = source.store().governance().frontier(account_id).unwrap();
        recovery.endpoint.close().await;
        drop(recovery);
        drop(target);
        let reopened = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match HubApp::open(Some(target_directory.path())) {
                    Ok(app) => break Arc::new(app),
                    Err(hub_store::StoreError::DataDirLocked(_)) => {
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    Err(error) => panic!("installed target must reopen: {error}"),
                }
            }
        })
        .await
        .unwrap();
        assert!(reopened.store().local_identity().unwrap().is_none());
        assert_eq!(
            reopened
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .unwrap()
                .bundle,
            original
        );
        let resumed = PendingPairingRecovery::start(
            Arc::clone(&reopened),
            EndpointMode::LocalOnly,
            qr.offer.session_id,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        assert!(!resumed.activation_acknowledged);
        // The resumed recovery delivers the current ACT manifest while its ready
        // signature continues to bind the original durable pending-era bundle.
        let report = resumed
            .complete_until(std::future::pending(), |_| {})
            .await
            .unwrap();
        assert_eq!(report.identity.account_id(), account_id);
        assert_eq!(report.identity.device_id(), qr.offer.initiator_device_id);
        assert_eq!(
            report.identity.device_generation(),
            qr.offer.proposed_device_generation
        );
        assert_eq!(
            reopened
                .store()
                .pairing_bootstraps()
                .get(account_id)
                .unwrap()
                .unwrap()
                .bundle,
            original
        );
        assert_eq!(
            reopened
                .store()
                .governance()
                .get(account_id, activation_id)
                .unwrap(),
            Some(activation)
        );
        assert_eq!(
            source.store().governance().frontier(account_id).unwrap(),
            frontier
        );
        assert_eq!(source.devices().list().unwrap().devices.len(), 2);
        assert!(
            reopened
                .store()
                .pending_paired_identity()
                .unwrap()
                .is_none()
        );
        server.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("installed ACT recovery restart must finish");
}

/// The approver root-authorizes one more (pending) device, as a second pairing does, and
/// serves the advanced authority.
fn authorize_another_pending_device(source: &HubApp, account_id: AccountId) -> GovernanceEnvelope {
    let current = source.current_manifest_authority(account_id).unwrap();
    let reduction = current.governance().reduction();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let height = reduction
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .unwrap()
        + 1;
    let root = source.unlock_local_root_windows().unwrap();
    let authorization = root
        .root()
        .authorize_pending_device(
            &device,
            IrohEndpointId::from_bytes([0x71; 32]),
            GovernanceRefs::new(reduction.governance_heads.clone()).unwrap(),
            height,
        )
        .unwrap();
    root.lock();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let complete = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    source
        .store()
        .append_governance_with_manifest(
            &authorization,
            &reduction.governance_heads,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    source
        .rebuild_current_account_authority(account_id)
        .unwrap();
    source.rebuild_account_view(account_id).unwrap();
    authorization
}

/// An installed, activated joiner whose approver moved on -- here another pairing -- before
/// it caught up resumes to a ready device: recovery hands it the approver's newer verified
/// governance, so its catch-up asks under the approver's current manifest.
#[tokio::test]
async fn installed_activation_resume_adopts_the_sources_newer_governance_before_catch_up() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let AuthorizedTarget {
            _source_directory,
            target_directory: _target_directory,
            source,
            target,
            account_id,
            qr,
            server,
            mailbox,
        } = staged_target(true).await;
        let recovery = PendingPairingRecovery::start(
            Arc::clone(&target),
            EndpointMode::LocalOnly,
            qr.offer.session_id,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        // Installed, self-activated and acknowledged; interrupted before catch-up.
        recovery.recover_bootstrap().await.unwrap();
        recovery.endpoint.close().await;
        drop(recovery);
        assert_eq!(
            source
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest(),
            target
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest()
        );

        let other = authorize_another_pending_device(&source, account_id);
        assert_ne!(
            source
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest(),
            target
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest()
        );

        let resumed = PendingPairingRecovery::start(
            Arc::clone(&target),
            EndpointMode::LocalOnly,
            qr.offer.session_id,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let report = resumed
            .complete_until(std::future::pending(), |_| {})
            .await
            .unwrap();
        assert_eq!(report.identity.account_id(), account_id);
        assert_eq!(report.identity.device_id(), qr.offer.initiator_device_id);
        assert_eq!(
            target
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest(),
            source
                .current_manifest_authority(account_id)
                .unwrap()
                .manifest()
        );
        assert_eq!(
            target
                .store()
                .governance()
                .get(account_id, other.unsigned.governance_op_id)
                .unwrap(),
            Some(other)
        );
        assert!(target.store().pending_paired_identity().unwrap().is_none());
        server.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("installed ACT resume after a source governance advance must finish");
}

/// The source committed activation, but the joiner missed the final step.
/// A stale catalog is refused, then two recovery requests hit the source's
/// admission window. Resume must finish the same device.
#[tokio::test]
async fn stale_catalog_then_two_recovery_refusals_resume_the_admitted_device() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let fixture = staged_target(true).await;
        let target = &fixture.target;
        let source = &fixture.source;
        let account = fixture.account_id;
        let session = fixture.qr.offer.session_id;
        let recovery = PendingPairingRecovery::start(
            Arc::clone(target),
            EndpointMode::LocalOnly,
            session,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        recovery.recover_bootstrap().await.unwrap();
        // The first two exchanges consume the per-peer admission window.
        recovery.recover_bootstrap().await.unwrap();
        let stale = target.current_manifest_authority(account).unwrap();
        authorize_another_pending_device(source, account);
        let owner = fixture.server.identity();
        let declined = target
            .device_catalog()
            .fetch_with_authority(
                &recovery.endpoint,
                fixture.server.endpoint_addr(),
                &recovery.device,
                &stale,
                owner.device_id(),
                owner.device_generation(),
                None,
                &mut OsEntropy,
            )
            .await;
        assert!(declined.is_err_and(|error| error.source_declined()));
        for _ in 0..2 {
            assert!(matches!(
                recovery.recover_bootstrap().await,
                Err(super::PairingRecoveryError::SourceUnavailable(_))
            ));
        }
        let frontier = source.store().governance().frontier(account).unwrap();
        assert!(matches!(
            recovery
                .complete_until(std::future::ready(()), |_| {})
                .await,
            Err(super::PairingRecoveryError::Cancelled)
        ));
        assert!(
            target
                .store()
                .bound_pairing_identity(session)
                .unwrap()
                .is_some()
        );
        assert!(
            PendingDevicePairing::start(
                Arc::clone(target),
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .is_err()
        );
        let resumed = PendingPairingRecovery::start(
            Arc::clone(target),
            EndpointMode::LocalOnly,
            session,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let report = resumed
            .complete_until(std::future::pending(), |_| {})
            .await
            .unwrap();
        assert_eq!(
            report.identity.device_id(),
            fixture.qr.offer.initiator_device_id
        );
        assert_eq!(
            source.store().governance().frontier(account).unwrap(),
            frontier
        );
        assert_eq!(
            source
                .current_manifest_authority(account)
                .unwrap()
                .manifest()
                .id_body
                .active_devices
                .len(),
            2
        );
        assert!(target.pairing_recovery_status().unwrap().is_none());
        fixture.server.shutdown().await.unwrap();
        fixture.mailbox.close().await;
    })
    .await
    .expect("a completed admission must not depend on the recovery budget");
}

#[tokio::test]
async fn review_removed_after_install_retains_identity_until_explicit_return_to_setup() {
    let fixture = staged_target(true).await;
    let session = fixture.qr.offer.session_id;
    let recovery = PendingPairingRecovery::start(
        Arc::clone(&fixture.target),
        EndpointMode::LocalOnly,
        session,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    recovery.recover_bootstrap().await.unwrap();
    let target = fixture.target.store();
    let installed = target.pending_paired_identity().unwrap().unwrap();
    let removal = fixture
        .source
        .devices()
        .prepare_revoke(installed.device_id(), installed.device_generation())
        .unwrap();
    fixture
        .source
        .devices()
        .commit_revoke(fixture.source.unlock_local_root_windows().unwrap(), removal)
        .unwrap();
    let error = recovery
        .complete_until(std::future::pending(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "pairing approval withdrawn");
    assert_eq!(
        target
            .bound_pairing_identity(session)
            .unwrap()
            .unwrap()
            .device_id(),
        installed.device_id()
    );
    assert!(
        !target
            .current_pairing_attempt()
            .unwrap()
            .unwrap()
            .discarding
    );
    target.request_pairing_discard(session).unwrap();
    target.finish_pairing_discard(session).await.unwrap();
    let next = PendingDevicePairing::start(
        Arc::clone(&fixture.target),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    assert_ne!(next.session_id(), session);
    assert!(
        next.complete_until(std::future::ready(()), |_| {})
            .await
            .is_err()
    );
    fixture.server.shutdown().await.unwrap();
    fixture.mailbox.close().await;
}

/// The kill can land after durable staging but before the root ever sees the
/// proposal. A generic recovery refusal must preserve that identity; only the
/// user's explicit cancellation may return the joiner to setup.
#[tokio::test]
async fn unapproved_staged_joiner_preserves_keys_until_explicit_return_to_setup() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let fixture = staged_target(false).await;
        let session = fixture.qr.offer.session_id;
        let (source, target) = (fixture.source.store(), fixture.target.store());
        let before = source.governance().frontier(fixture.account_id).unwrap();
        let pending = target.pending_paired_identity().unwrap().unwrap();
        assert!(
            target
                .pairing_bootstraps()
                .get(fixture.account_id)
                .unwrap()
                .is_none()
        );
        let recovery = PendingPairingRecovery::start(
            Arc::clone(&fixture.target),
            EndpointMode::LocalOnly,
            session,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        assert!(matches!(
            recovery
                .complete_until(std::future::pending::<()>(), |_| {})
                .await,
            Err(super::PairingRecoveryError::SourceUnavailable(_))
        ));
        assert_eq!(
            target
                .pending_paired_identity()
                .unwrap()
                .unwrap()
                .device_id(),
            pending.device_id()
        );
        let retained = target.pending_paired_identity().unwrap().unwrap();
        assert!(retained.matches_authorization(pending.transcript(), pending.proposal()));
        assert_eq!(
            retained.device_vault().encode().unwrap(),
            pending.device_vault().encode().unwrap()
        );
        assert!(target.local_identity().unwrap().is_none());
        assert_eq!(
            fixture
                .target
                .pairing_recovery_status()
                .unwrap()
                .unwrap()
                .stage,
            None
        );
        assert_eq!(
            source.governance().frontier(fixture.account_id).unwrap(),
            before
        );

        target.request_pairing_discard(session).unwrap();
        target.finish_pairing_discard(session).await.unwrap();
        assert!(fixture.target.pairing_recovery_status().unwrap().is_none());
        assert!(target.pending_paired_identity().unwrap().is_none());
        let fresh = PendingDevicePairing::start(
            Arc::clone(&fixture.target),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let fresh_qr =
            decode_pairing_qr(fresh.pairing_code().expect("forward pairing code")).unwrap();
        assert_ne!(fresh_qr.offer.session_id, session);
        let cancel = tokio::sync::oneshot::channel::<()>();
        cancel.0.send(()).unwrap();
        assert!(matches!(
            fresh
                .complete_until(
                    async {
                        let _ = cancel.1.await;
                    },
                    |_| {}
                )
                .await,
            Err(crate::DevicePairingError::Cancelled)
        ));
        fixture.server.shutdown().await.unwrap();
        fixture.mailbox.close().await;
    })
    .await
    .expect("an unapproved staging has a bounded explicit restart path");
}
