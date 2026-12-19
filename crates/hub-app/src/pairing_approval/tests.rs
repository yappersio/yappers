use std::sync::Arc;

#[cfg(windows)]
use hub_core::bounded::BoundedVec;
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOpUnsigned,
        derive_operation_id, derive_scope_id,
    },
    limits::PAIRING_SESSION_CONTROL_TTL_MS,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
    },
    wire::{DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, EntropyError, EntropySource, IrohEndpointSecret, UnlockThrottle,
    VaultPassword, VaultRecord, create_pairing_authorization_proposal,
    verify_pairing_authorization_proposal,
};
use hub_net::{
    DeviceCatalogHandler, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    PairingClient, PairingClientError, PairingHandler,
};
use hub_store::{DeviceRouteSelector, PairingBootstrapStage};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::{EndpointAddr, SecretKey};

use super::{
    PairingApprovalError, PairingApprovalUseCases, ROOT_AUTHORIZATION_STAGE_TTL_MS,
    ReceivedPairingAuthorization,
};
use crate::{
    DeviceCatalogError, DeviceCatalogIngress, HubApp, PairingBootstrapSourceError,
    PairingCatchUpError, PairingConfirmationService, PairingNow,
    pairing_service::tests::{FixedClock, Fixture, PatternEntropy},
    sync::{
        AccountDocumentDescriptor, DeviceSyncHandler, DeviceSyncRuntimeConfig, DocumentActor,
        DocumentLimits,
    },
};

mod review;
mod three_device_pairing_revoke;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct FailOnceEntropy {
    value: u8,
    calls: usize,
    fail_at: usize,
}

impl EntropySource for FailOnceEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let call = self.calls;
        self.calls += 1;
        if call == self.fail_at {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(self.value);
        self.value = self.value.wrapping_add(1);
        Ok(())
    }
}

/// DEV-03: the joiner's finished-session close is the same user-visible outcome as a code
/// this device already spent, not a generic approval failure.
#[test]
fn a_finished_session_reads_as_a_used_code() {
    assert!(matches!(
        PairingApprovalError::from(PairingClientError::SessionFinished),
        PairingApprovalError::CodeAlreadyUsed
    ));
    assert!(matches!(
        PairingApprovalError::from(PairingClientError::Timeout),
        PairingApprovalError::Network(PairingClientError::Timeout)
    ));
}

#[tokio::test]
async fn production_approval_reuses_exact_source_after_post_install_failure() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
    install_initial_governance(&approver_app, &fixture);
    let pre_pairing_manifest = decode_canonical_body::<ManifestGovernanceProof>(
        manifest_proof(&approver_app, fixture.root.account_id()).as_slice(),
    )
    .unwrap()
    .manifest
    .decode()
    .unwrap();
    let mut pre_pairing_catalog = ManifestCatalog::new();
    pre_pairing_catalog
        .validate_and_insert(
            &pre_pairing_manifest,
            &governance_operations(&approver_app, fixture.root.account_id()),
        )
        .unwrap();
    approver_app
        .store()
        .manifests()
        .put_trusted(
            &pre_pairing_catalog
                .validated_manifest(pre_pairing_manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();

    let new_device_directory = tempfile::tempdir().unwrap();
    let new_device_app = Arc::new(HubApp::open(Some(new_device_directory.path())).unwrap());
    let new_device_store = new_device_app.shared_store();
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        FailOnceEntropy {
            value: 80,
            calls: 0,
            fail_at: 2,
        },
        // The joiner signs its initial route at the pairing wall clock, which must be nonzero.
        FixedClock::new(PairingNow::new(1, 0)),
        Arc::clone(&new_device_store),
    );
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();

    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service))
        .unwrap()
        .spawn()
        .unwrap();
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let destination = router.endpoint().addr();

    PairingClient::new()
        .confirm(
            &endpoint,
            destination.clone(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
        )
        .await
        .unwrap();

    let approval = approver_app.pairing_approval();
    let received = approval
        .request_authorization(
            crate::pairing_comparison::confirmed_for_test(),
            &endpoint,
            destination.clone(),
            fixture.transcript.clone(),
        )
        .await
        .unwrap();
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;
    assert_pending_authorization(&approver_app, &fixture, &authorized);
    let prepared_bootstrap = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();

    let wrong_destination = EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public());
    assert!(matches!(
        approval
            .send_bootstrap(
                &endpoint,
                wrong_destination,
                &fixture.session_secret(),
                &prepared_bootstrap,
                &mut PatternEntropy(100),
            )
            .await,
        Err(PairingApprovalError::Network(
            PairingClientError::EndpointMismatch
        ))
    ));

    assert!(
        approval
            .send_bootstrap(
                &endpoint,
                destination.clone(),
                &fixture.session_secret(),
                &prepared_bootstrap,
                &mut PatternEntropy(110),
            )
            .await
            .is_err()
    );
    let installed_before_retry = new_device_store
        .pairing_bootstraps()
        .get(authorized.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        installed_before_retry.stage,
        PairingBootstrapStage::CatchingUp
    );

    assert_eq!(
        installed_before_retry.bundle,
        *prepared_bootstrap.source.bundle()
    );
    let original_bootstrap_hash =
        hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&installed_before_retry.bundle)
            .unwrap();
    assert_eq!(
        original_bootstrap_hash,
        prepared_bootstrap.source.bootstrap_hash()
    );

    let account_document = add_account_document(&approver_app, &fixture, authorized.account_id());
    approver_app
        .rebuild_account(
            authorized.account_id(),
            std::slice::from_ref(&account_document.body),
        )
        .unwrap();
    let report = approval
        .send_bootstrap(
            &endpoint,
            destination.clone(),
            &fixture.session_secret(),
            &prepared_bootstrap,
            &mut PatternEntropy(115),
        )
        .await
        .unwrap();
    assert_eq!(report.account_id, fixture.root.account_id());
    assert_eq!(report.device_id, fixture.initiator.device_id());
    assert_eq!(report.device_generation, fixture.initiator.generation());
    assert_eq!(
        installed_before_retry
            .bundle
            .manifest
            .decode()
            .unwrap()
            .manifest_id,
        report.manifest_id
    );
    assert_eq!(
        installed_before_retry.bundle.authorization_operation_id,
        report.authorization_operation_id
    );

    let installed_after_retry = new_device_store
        .pairing_bootstraps()
        .get(authorized.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(installed_after_retry.bundle, installed_before_retry.bundle);
    assert_eq!(
        hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&installed_after_retry.bundle,)
            .unwrap(),
        original_bootstrap_hash
    );
    let approver_authority = approver_app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    let joiner_authority = new_device_app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    assert_eq!(approver_authority.manifest(), joiner_authority.manifest());
    assert_ne!(
        approver_authority.manifest(),
        &installed_before_retry.bundle.manifest.decode().unwrap()
    );
    let generation = approver_authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.initiator.device_id())
        .unwrap()
        .generations
        .last()
        .unwrap();
    assert!(generation.active);
    assert!(!generation.pending);
    assert_eq!(
        generation.selected_authorization_id,
        Some(installed_before_retry.bundle.authorization_operation_id)
    );
    let activation_id = generation.activation_id.unwrap();
    let activation = approver_app
        .store()
        .governance()
        .get(authorized.account_id(), activation_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        new_device_store
            .governance()
            .get(authorized.account_id(), activation_id)
            .unwrap(),
        Some(activation.clone())
    );
    let activation_payload = decode_canonical_body::<hub_core::governance::DeviceActivatedPayload>(
        activation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    assert_eq!(
        activation_payload.authorization_op_id,
        installed_before_retry.bundle.authorization_operation_id
    );
    assert_eq!(activation_payload.bootstrap_hash, original_bootstrap_hash);
    assert!(
        approver_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == fixture.initiator.device_id()
                && entry.device_generation == fixture.initiator.generation()
                && entry.signing_public_key == fixture.initiator.signing_key().public_key()
                && entry.encryption_public_key == fixture.initiator.encryption_key().public_key()
                && entry.iroh_endpoint_id == fixture.transcript.offer.initiator_endpoint_id)
    );

    let approver_proof = manifest_proof(&approver_app, authorized.account_id());
    let new_device_proof = manifest_proof(&new_device_app, authorized.account_id());
    let catalog_ingress = DeviceCatalogIngress::new(
        Arc::clone(&approver_app),
        Arc::clone(&fixture.approver),
        approver_proof,
    )
    .unwrap();
    let catalog_router = HubRouterBuilder::new(endpoint.clone())
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(catalog_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let fetched = new_device_app
        .device_catalog()
        .fetch(
            router.endpoint(),
            catalog_router.endpoint().addr(),
            &fixture.initiator,
            &new_device_proof,
            fixture.approver.device_id(),
            fixture.approver.generation(),
            &mut PatternEntropy(117),
        )
        .await
        .unwrap();
    let stale_fetched = fetched.clone();
    // The document was published after pending authorization and before ready.
    // Its historical manifest remains evidence after ACT creates the current one.
    let mut expected_manifests = vec![
        pre_pairing_manifest.clone(),
        installed_before_retry.bundle.manifest.decode().unwrap(),
    ];
    expected_manifests.sort_by_key(|manifest| manifest.manifest_id);
    expected_manifests.dedup_by_key(|manifest| manifest.manifest_id);
    assert_eq!(fetched.manifests(), expected_manifests.as_slice());
    assert!(fetched.evidence().pages.iter().all(
        |page| page.unsigned.responder_manifest_id == approver_authority.manifest().manifest_id
    ));
    assert_eq!(fetched.entries().len(), 1);
    assert!(!fetched.entries()[0].heads.as_slice().is_empty());
    assert!(matches!(
        new_device_app
            .pairing_catch_up()
            .complete(
                installed_before_retry.bundle.session_id,
                router.endpoint(),
                catalog_router.endpoint().addr(),
                &fixture.initiator,
                &new_device_proof,
                &fetched,
                &mut PatternEntropy(118),
            )
            .await,
        Err(PairingCatchUpError::DeviceSync(_))
    ));
    assert_eq!(
        new_device_store
            .pairing_bootstraps()
            .get(authorized.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::HistoryUnavailable
    );
    let stored_catalog = new_device_store
        .pairing_catch_up()
        .get(authorized.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(&stored_catalog, fetched.evidence());
    assert_eq!(
        stored_catalog.pages[0].unsigned.catalog_id,
        fetched.catalog_id()
    );
    let stored_entries = stored_catalog
        .pages
        .iter()
        .flat_map(|page| page.unsigned.entries.as_slice())
        .collect::<Vec<_>>();
    assert_eq!(stored_entries.len(), 1);
    assert_eq!(stored_entries[0].heads, fetched.entries()[0].heads);
    assert_eq!(
        stored_catalog.request.unsigned.requester_device_id,
        fixture.initiator.device_id()
    );
    assert_eq!(
        stored_catalog.pages[0].unsigned.responder_device_id,
        fixture.approver.device_id()
    );

    catalog_router.shutdown().await.unwrap();
    let sync_catalog_ingress = DeviceCatalogIngress::new(
        Arc::clone(&approver_app),
        Arc::clone(&fixture.approver),
        manifest_proof(&approver_app, authorized.account_id()),
    )
    .unwrap();
    let sync_endpoint =
        EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let sync_router = HubRouterBuilder::new(sync_endpoint.clone())
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(sync_catalog_ingress),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                Arc::clone(&approver_app),
                Arc::clone(&fixture.approver),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let catch_up = new_device_app
        .pairing_catch_up()
        .complete(
            installed_before_retry.bundle.session_id,
            router.endpoint(),
            sync_router.endpoint().addr(),
            &fixture.initiator,
            &new_device_proof,
            &fetched,
            &mut PatternEntropy(119),
        )
        .await
        .unwrap();
    assert!(!catch_up.already_ready);
    assert_eq!(catch_up.documents.len(), 1);
    assert_eq!(catch_up.refreshed_peer_governance, 0);
    assert_eq!(
        new_device_store
            .manifests()
            .get_trusted(authorized.account_id(), pre_pairing_manifest.manifest_id)
            .unwrap(),
        Some(pre_pairing_manifest)
    );
    let local_catalog = new_device_store
        .documents()
        .catalog_entries(authorized.account_id())
        .unwrap();
    assert_eq!(local_catalog.len(), 1);
    assert_eq!(
        local_catalog[0].heads.as_slice(),
        fetched.entries()[0].heads.as_slice()
    );
    assert_eq!(
        new_device_store
            .pairing_bootstraps()
            .get(authorized.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::Ready
    );
    let repeated = new_device_app
        .pairing_catch_up()
        .complete(
            installed_before_retry.bundle.session_id,
            router.endpoint(),
            sync_router.endpoint().addr(),
            &fixture.initiator,
            &new_device_proof,
            &fetched,
            &mut PatternEntropy(120),
        )
        .await
        .unwrap();
    assert!(repeated.already_ready);
    assert!(repeated.documents.is_empty());
    assert_eq!(repeated.ready, catch_up.ready);

    let stale_authority = new_device_app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    append_target_revoke(&approver_app, &fixture);
    append_target_revoke(&new_device_app, &fixture);
    assert!(matches!(
        new_device_app.device_catalog().record_pairing_catch_up(
            installed_before_retry.bundle.session_id,
            &stale_fetched,
            &stale_authority
        ),
        Err(DeviceCatalogError::AuthorityChanged)
    ));
    assert_eq!(
        new_device_store
            .pairing_catch_up()
            .get(authorized.account_id())
            .unwrap()
            .unwrap(),
        stored_catalog
    );
    assert!(matches!(
        approval
            .send_bootstrap(
                &endpoint,
                destination,
                &fixture.session_secret(),
                &prepared_bootstrap,
                &mut PatternEntropy(116),
            )
            .await,
        Err(PairingApprovalError::Bootstrap(
            PairingBootstrapSourceError::GovernanceChanged
        ))
    ));

    endpoint.close().await;
    sync_endpoint.close().await;
    sync_router.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
}

#[test]
fn expired_root_stage_needs_fresh_unlock_for_clean_retry() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(0, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified.clone(),
        clock: Arc::new(clock.clone()),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };
    clock.set(PairingNow::new(0, 426_000));
    let prepared = approval.prepare_root_authorization(received).unwrap();
    clock.set(PairingNow::new(
        0,
        426_000 + ROOT_AUTHORIZATION_STAGE_TTL_MS,
    ));
    let fresh_use_cases =
        PairingApprovalUseCases::with_clock(&approver_app, FixedClock::new(PairingNow::new(0, 0)));

    assert!(matches!(
        fresh_use_cases.authorize_with_root(unlock_root_session(), prepared),
        Err(PairingApprovalError::Expired)
    ));
    let page = approver_app
        .store()
        .governance()
        .load_page(fixture.root.account_id(), None, 512)
        .unwrap();
    assert_eq!(page.operations.len(), 1);

    let retry_clock = FixedClock::new(PairingNow::new(0, 0));
    let retry = PairingApprovalUseCases::with_clock(&approver_app, retry_clock.clone());
    let retry_received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(retry_clock),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };
    let retry_prepared = retry.prepare_root_authorization(retry_received).unwrap();
    retry
        .authorize_with_root(unlock_root_session(), retry_prepared)
        .unwrap();
    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
}

#[test]
fn root_stage_starts_after_stable_preparation() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(0, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript,
        proposal: verified,
        clock: Arc::new(clock.clone()),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };

    clock.set(PairingNow::new(0, 426_000));
    let prepared = approval.prepare_root_authorization(received).unwrap();
    approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn stable_authorization_admits_valid_initial_route_after_commit() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let route = initial_route(&fixture, 10_000);
    let proposal = create_pairing_authorization_proposal(
        &fixture.initiator,
        &fixture.transcript,
        Some(route.clone()),
    )
    .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(2, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(clock),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
    assert_pending_authorization(&approver_app, &fixture, &authorized);
    activate_installed_target_and_admit_route(&approver_app, &fixture, &approval, &authorized)
        .await;
    let selector = DeviceRouteSelector {
        account_id: fixture.root.account_id(),
        device_id: fixture.initiator.device_id(),
        device_generation: fixture.initiator.generation(),
    };
    let state = approver_app
        .store()
        .device_routes()
        .state(selector)
        .unwrap()
        .unwrap();
    assert_eq!(state.selected_envelope(), Some(&route));
}

#[cfg(windows)]
#[tokio::test]
async fn expired_initial_route_does_not_block_stable_authorization() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let route = initial_route(&fixture, 10_000);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, Some(route))
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(2, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(clock.clone()),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    clock.set(PairingNow::new(10_000, 0));
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
    assert_pending_authorization(&approver_app, &fixture, &authorized);
    activate_installed_target_and_admit_route(&approver_app, &fixture, &approval, &authorized)
        .await;
    let selector = DeviceRouteSelector {
        account_id: fixture.root.account_id(),
        device_id: fixture.initiator.device_id(),
        device_generation: fixture.initiator.generation(),
    };
    let state = approver_app
        .store()
        .device_routes()
        .state(selector)
        .unwrap()
        .unwrap();
    assert_eq!(state.maximum_generation(), 1);
    assert!(state.expired());
    assert!(state.selected_envelope().is_none());
    assert!(state.selected_digest().is_some());
}

#[cfg(windows)]
#[tokio::test]
async fn forged_initial_route_does_not_block_stable_authorization() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let mut route = initial_route(&fixture, 10_000);
    route.device_signature = hub_core::wire::Ed25519Signature::from_bytes([99; 64]);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, Some(route))
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(2, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(clock),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
    assert_pending_authorization(&approver_app, &fixture, &authorized);
    activate_installed_target_and_admit_route(&approver_app, &fixture, &approval, &authorized)
        .await;
    let selector = DeviceRouteSelector {
        account_id: fixture.root.account_id(),
        device_id: fixture.initiator.device_id(),
        device_generation: fixture.initiator.generation(),
    };
    assert!(
        approver_app
            .store()
            .device_routes()
            .state(selector)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn bootstrap_stage_starts_after_exact_bundle_freezes() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(0, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(clock.clone()),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;

    const PRE_FREEZE_WORK_MS: u64 = 456_660;
    clock.set(PairingNow::new(0, PRE_FREEZE_WORK_MS));
    let delivery = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    clock.set(PairingNow::new(
        0,
        PRE_FREEZE_WORK_MS + PAIRING_SESSION_CONTROL_TTL_MS,
    ));
    let destination = EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public());
    assert!(matches!(
        approval
            .send_bootstrap(
                &endpoint,
                destination,
                &fixture.session_secret(),
                &delivery,
                &mut PatternEntropy(91),
            )
            .await,
        Err(PairingApprovalError::Expired)
    ));
    endpoint.close().await;
}

/// A delivery whose activation the approver already accepted -- the joiner installed, signed
/// it and the approver appended it, then the transport failed at the final close -- reports the
/// delivered device on retry instead of a changed governance; a revoked target is refused.
#[cfg(windows)]
#[tokio::test]
async fn a_delivery_retry_after_the_target_activated_reports_the_delivered_device() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = HubApp::open(Some(approver_directory.path())).unwrap();
    install_initial_governance(&approver_app, &fixture);
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let clock = FixedClock::new(PairingNow::new(2, 0));
    let approval = PairingApprovalUseCases::with_clock(&approver_app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verified,
        clock: Arc::new(clock),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;
    let delivery =
        activate_installed_target_and_admit_route(&approver_app, &fixture, &approval, &authorized)
            .await;
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    // The joiner is gone: there is nothing left to deliver to it.
    let gone = EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public());
    let report = approval
        .send_bootstrap(
            &endpoint,
            gone.clone(),
            &fixture.session_secret(),
            &delivery,
            &mut PatternEntropy(150),
        )
        .await
        .unwrap();
    assert_eq!(report.account_id, fixture.root.account_id());
    assert_eq!(report.device_id, fixture.initiator.device_id());
    assert_eq!(report.device_generation, fixture.initiator.generation());
    assert_eq!(
        report.authorization_operation_id,
        authorized
            .authorization
            .operation()
            .unsigned
            .governance_op_id
    );

    append_target_revoke(&approver_app, &fixture);
    assert!(matches!(
        approval
            .send_bootstrap(
                &endpoint,
                gone,
                &fixture.session_secret(),
                &delivery,
                &mut PatternEntropy(151),
            )
            .await,
        Err(PairingApprovalError::Bootstrap(
            PairingBootstrapSourceError::GovernanceChanged
        ))
    ));
    endpoint.close().await;
}

/// Another governance operation -- a second pairing's authorization here -- landing while the
/// frozen bootstrap waits for delivery leaves this target's authorization as it was: the exact
/// frozen bundle is still delivered and the joiner activates.
#[tokio::test]
async fn an_unrelated_governance_advance_does_not_fail_the_frozen_delivery() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
    install_initial_governance(&approver_app, &fixture);
    let new_device_directory = tempfile::tempdir().unwrap();
    let new_device_app = Arc::new(HubApp::open(Some(new_device_directory.path())).unwrap());
    let new_device_store = new_device_app.shared_store();
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(170),
        FixedClock::new(PairingNow::new(1, 0)),
        Arc::clone(&new_device_store),
    );
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service))
        .unwrap()
        .spawn()
        .unwrap();
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let destination = router.endpoint().addr();
    PairingClient::new()
        .confirm(
            &endpoint,
            destination.clone(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(171),
        )
        .await
        .unwrap();
    let approval = approver_app.pairing_approval();
    let received = approval
        .request_authorization(
            crate::pairing_comparison::confirmed_for_test(),
            &endpoint,
            destination.clone(),
            fixture.transcript.clone(),
        )
        .await
        .unwrap();
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap()
        .0;
    let delivery = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();

    let unrelated = append_unrelated_pending_authorization(&approver_app, &fixture);
    let report = approval
        .send_bootstrap(
            &endpoint,
            destination.clone(),
            &fixture.session_secret(),
            &delivery,
            &mut PatternEntropy(172),
        )
        .await
        .unwrap();
    assert_eq!(
        report.manifest_id,
        delivery
            .source
            .bundle()
            .manifest
            .decode()
            .unwrap()
            .manifest_id
    );
    assert_eq!(
        new_device_store
            .pairing_bootstraps()
            .get(authorized.account_id())
            .unwrap()
            .unwrap()
            .bundle,
        *delivery.source.bundle()
    );
    let authority = approver_app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    let generation = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.initiator.device_id())
        .unwrap()
        .generations
        .last()
        .unwrap();
    assert!(generation.active);
    assert!(
        authority
            .operations()
            .iter()
            .any(|operation| operation == &unrelated)
    );

    // Its retry reports the delivered device without reaching the joiner again.
    router.shutdown().await.unwrap();
    assert_eq!(
        approval
            .send_bootstrap(
                &endpoint,
                destination,
                &fixture.session_secret(),
                &delivery,
                &mut PatternEntropy(173),
            )
            .await
            .unwrap(),
        report
    );
    endpoint.close().await;
}

/// The root authorizes one more pending device, unrelated to the fixture's pairing.
fn append_unrelated_pending_authorization(
    app: &HubApp,
    fixture: &Fixture,
) -> hub_core::governance::GovernanceEnvelope {
    let operations = governance_operations(app, fixture.root.account_id());
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let snapshot = complete.authority_snapshot().unwrap();
    let manifest = snapshot.manifest();
    let height = complete
        .reduction()
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .unwrap()
        .checked_add(1)
        .unwrap();
    let other = hub_crypto::DeviceKeyBundle::generate(1, &mut PatternEntropy(160)).unwrap();
    let authorization = fixture
        .root
        .authorize_pending_device(
            &other,
            hub_core::ids::IrohEndpointId::from_bytes([161; 32]),
            GovernanceRefs::new(manifest.id_body.governance_heads.clone().into_inner()).unwrap(),
            height,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&authorization, manifest.id_body.governance_heads.as_slice())
        .unwrap();
    authorization
}

/// Step 3 of the checkpoint lane, end to end: an account with a long governance history (40
/// authorize + revoke cycles of other devices) pairs a new device. The approval writes the
/// checkpoint before the authorization (with the approver's checkpoint seen, the only live
/// device, so the history below it is dropped at once); the joiner installs the pruned,
/// checkpoint-rooted governance and both reach the same current authority.
#[tokio::test]
async fn a_long_history_is_checkpointed_at_pairing_and_the_joiner_installs_it() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
    install_initial_governance(&approver_app, &fixture);
    let account_id = fixture.root.account_id();
    // The genesis manifest stays a stored trusted manifest and an account-view source
    // operation names it: both fall below the checkpoint once it prunes.
    let genesis = governance_operations(&approver_app, account_id);
    let genesis_manifest = validate_complete_governance(account_id, &genesis)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&genesis_manifest, &genesis)
        .unwrap();
    approver_app
        .store()
        .put_manifest_at_governance_frontier(
            genesis_manifest.id_body.governance_heads.as_slice(),
            &catalog
                .validated_manifest(genesis_manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();
    add_account_document(&approver_app, &fixture, account_id);
    let mut frontier = governance_operations(&approver_app, account_id)
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<Vec<_>>();
    let mut height = 1;
    for marker in 0..40_u8 {
        let other =
            hub_crypto::DeviceKeyBundle::generate(1, &mut PatternEntropy(marker.wrapping_add(150)))
                .unwrap();
        let authorize = fixture
            .root
            .authorize_device(
                &other,
                hub_core::ids::IrohEndpointId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height,
            )
            .unwrap();
        frontier = approver_app
            .store()
            .governance()
            .append(&authorize, &frontier)
            .unwrap();
        let revoke = fixture
            .root
            .revoke_device(
                other.device_id(),
                1,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height + 1,
            )
            .unwrap();
        frontier = approver_app
            .store()
            .governance()
            .append(&revoke, &frontier)
            .unwrap();
        height += 2;
    }
    let history = governance_operations(&approver_app, account_id).len();
    assert_eq!(history, 81);

    let new_device_directory = tempfile::tempdir().unwrap();
    let new_device_app = Arc::new(HubApp::open(Some(new_device_directory.path())).unwrap());
    let new_device_store = new_device_app.shared_store();
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(80),
        FixedClock::new(PairingNow::new(1, 0)),
        Arc::clone(&new_device_store),
    );
    service.create_local(fixture.qr_payload()).unwrap();
    service.auto_match_comparisons_for_test();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service))
        .unwrap()
        .spawn()
        .unwrap();
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let destination = router.endpoint().addr();
    PairingClient::new()
        .confirm(
            &endpoint,
            destination.clone(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
        )
        .await
        .unwrap();

    let approval = approver_app.pairing_approval();
    let received = approval
        .request_authorization(
            crate::pairing_comparison::confirmed_for_test(),
            &endpoint,
            destination.clone(),
            fixture.transcript.clone(),
        )
        .await
        .unwrap();
    let mut prepared = approval.prepare_root_authorization(received).unwrap();
    let root = unlock_root_session();
    approval.checkpoint_before_authorization(&root, &fixture.approver, &mut prepared);
    let held = governance_operations(&approver_app, account_id);
    assert!(
        held.len() < history,
        "the checkpoint pruned nothing: {} held",
        held.len()
    );
    // The account view rebuilds over the pruned governance: the stored genesis manifest and
    // the source operation that names it are below the checkpoint and judged against it.
    approver_app.rebuild_account_view(account_id).unwrap();
    let current_heads = approver_app
        .current_manifest_authority(account_id)
        .unwrap()
        .governance()
        .reduction()
        .governance_heads
        .clone();
    assert_eq!(
        approver_app
            .store()
            .account_views()
            .current_header(account_id)
            .unwrap()
            .unwrap()
            .governance_heads
            .as_slice(),
        current_heads.as_slice()
    );
    let authorized = approval.authorize_with_root(root, prepared).unwrap().0;
    assert_pending_authorization(&approver_app, &fixture, &authorized);
    let prepared_bootstrap = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();
    approval
        .send_bootstrap(
            &endpoint,
            destination.clone(),
            &fixture.session_secret(),
            &prepared_bootstrap,
            &mut PatternEntropy(115),
        )
        .await
        .unwrap();

    let approver_authority = approver_app.current_manifest_authority(account_id).unwrap();
    let joiner_authority = new_device_app
        .current_manifest_authority(account_id)
        .unwrap();
    assert_eq!(approver_authority.manifest(), joiner_authority.manifest());
    assert!(
        approver_authority
            .governance()
            .reduction()
            .base_checkpoint
            .is_some()
    );
    assert!(governance_operations(&new_device_app, account_id).len() < history);
}

fn install_initial_governance(app: &HubApp, fixture: &Fixture) {
    let proof = decode_canonical_body::<ManifestGovernanceProof>(
        fixture
            .transcript
            .challenge
            .manifest_authority
            .inline_manifest_proof
            .as_ref()
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    let operation = &proof.governance_operations.as_slice()[0];
    let frontier = app.store().governance().append(operation, &[]).unwrap();
    assert_eq!(frontier, vec![operation.unsigned.governance_op_id]);
}

#[cfg(windows)]
fn initial_route(fixture: &Fixture, expires_at_ms: u64) -> hub_core::manifest::DeviceRouteEnvelope {
    fixture
        .initiator
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: fixture.root.account_id(),
            device_id: fixture.initiator.device_id(),
            device_generation: fixture.initiator.generation(),
            route_generation: 1,
            issued_at_ms: 1,
            expires_at_ms,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn add_account_document(
    app: &HubApp,
    fixture: &Fixture,
    account_id: hub_core::ids::AccountId,
) -> AccountDocumentDescriptor {
    let body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let descriptor = AccountDocumentDescriptor::new(account_id, body.clone()).unwrap();
    let governance = governance_operations(app, account_id);
    let manifest_id = validate_complete_governance(account_id, &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .manifest_id;
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: fixture.approver.device_id(),
        author_device_generation: fixture.approver.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![71]).unwrap(),
    };
    let operation = fixture
        .approver
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = operation.clone();
    app.local_documents()
        .publish(
            &local,
            None,
            descriptor.clone(),
            DocumentActor::new(fixture.approver.device_id(), fixture.approver.generation())
                .unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    descriptor
}

fn manifest_proof(app: &HubApp, account_id: hub_core::ids::AccountId) -> ManifestProofBytes {
    let governance = governance_operations(app, account_id);
    let manifest = validate_complete_governance(account_id, &governance).unwrap();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(manifest.authority_snapshot().unwrap().manifest().clone()),
        )
        .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(governance).unwrap(),
        checkpoint: None,
    };
    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap()
}

fn governance_operations(
    app: &HubApp,
    account_id: hub_core::ids::AccountId,
) -> Vec<hub_core::governance::GovernanceEnvelope> {
    let repository = app.store().governance();
    let first = repository.load_page(account_id, None, 512).unwrap();
    let frontier = first.frontier.clone();
    let mut operations = first.operations;
    let mut cursor = first.next_operation_id;
    while let Some(after) = cursor {
        let page = repository
            .load_continuation_page(account_id, after, &frontier, 512)
            .unwrap();
        operations.extend(page.operations);
        cursor = page.next_operation_id;
    }
    operations
}

fn assert_pending_authorization(
    app: &HubApp,
    fixture: &Fixture,
    authorized: &super::AuthorizedPairingDevice,
) {
    let authority = app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    let generation = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.initiator.device_id())
        .unwrap()
        .generations
        .last()
        .unwrap();
    assert!(generation.pending);
    assert!(!generation.active);
    assert_eq!(generation.activation_id, None);
    assert_eq!(
        generation.selected_authorization_id,
        Some(
            authorized
                .authorization
                .operation()
                .unsigned
                .governance_op_id
        )
    );
    assert_eq!(
        authorized
            .authorization
            .operation()
            .unsigned
            .id_body
            .action_schema_version,
        2
    );
    let payload = generation.authorization.as_ref().unwrap();
    assert_eq!(
        payload.signing_public_key,
        fixture.initiator.signing_key().public_key()
    );
    assert_eq!(
        payload.encryption_public_key,
        fixture.initiator.encryption_key().public_key()
    );
    assert_eq!(
        payload.iroh_endpoint_id,
        fixture.transcript.offer.initiator_endpoint_id
    );
    assert!(
        authorized
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|device| device.device_id != fixture.initiator.device_id())
    );
    assert!(
        app.store()
            .device_routes()
            .state(DeviceRouteSelector {
                account_id: authorized.account_id(),
                device_id: fixture.initiator.device_id(),
                device_generation: fixture.initiator.generation(),
            })
            .unwrap()
            .is_none()
    );
}

#[cfg(windows)]
async fn activate_installed_target_and_admit_route(
    app: &HubApp,
    fixture: &Fixture,
    approval: &PairingApprovalUseCases<'_>,
    authorized: &super::AuthorizedPairingDevice,
) -> super::PreparedPairingBootstrapDelivery {
    let prepared = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), authorized)
        .unwrap();
    let bundle = prepared.source.bundle();
    let directory = tempfile::tempdir().unwrap();
    let target_store = hub_store::Store::open(Some(directory.path())).unwrap();
    let vault = VaultRecord::seal_device_windows(
        authorized.account_id(),
        &fixture.initiator,
        &IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        &mut PatternEntropy(140),
    )
    .unwrap();
    let proposal = create_pairing_authorization_proposal(
        &fixture.initiator,
        &fixture.transcript,
        authorized.authorization.initial_route().cloned(),
    )
    .unwrap();
    let approver_manifest = decode_canonical_body::<ManifestGovernanceProof>(
        fixture
            .transcript
            .challenge
            .manifest_authority
            .inline_manifest_proof
            .as_ref()
            .unwrap()
            .as_slice(),
    )
    .unwrap()
    .manifest
    .decode()
    .unwrap();
    let identity = hub_store::PairedIdentity::new_with_verified_approver_manifest(
        vault,
        fixture.transcript.clone(),
        proposal,
        approver_manifest,
    )
    .unwrap();
    target_store
        .begin_pairing_attempt(bundle.session_id)
        .unwrap();
    target_store.bind_pairing_attempt(&identity).unwrap();
    target_store.stage_paired_identity(&identity).unwrap();
    let exporter = hub_crypto::PairingExporterSecret::try_from_bytes([141; 32]).unwrap();
    let sealed = hub_crypto::seal_pairing_bootstrap(
        &fixture.session_secret(),
        &exporter,
        &fixture.transcript,
        bundle,
        &mut PatternEntropy(142),
    )
    .unwrap();
    let opened = hub_crypto::open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &fixture.session_secret(),
        &exporter,
        &fixture.transcript,
        &sealed,
    )
    .unwrap();
    target_store
        .pairing_bootstraps()
        .install_opened_for_pending_identity(
            &opened,
            &governance_operations(app, authorized.account_id()),
        )
        .unwrap();
    let (activation, _) = crate::pairing_activation::activate_installed_pairing(
        &target_store,
        authorized.account_id(),
        &fixture.initiator,
    )
    .unwrap();
    let payload = decode_canonical_body::<hub_core::governance::DeviceActivatedPayload>(
        activation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    assert_eq!(
        payload.authorization_op_id,
        bundle.authorization_operation_id
    );
    assert_eq!(
        payload.bootstrap_hash,
        hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(
            &target_store
                .pairing_bootstraps()
                .get(authorized.account_id())
                .unwrap()
                .unwrap()
                .bundle,
        )
        .unwrap()
    );
    let provider = super::CurrentPairingGovernanceProvider {
        source: &prepared.source,
        store: app.store(),
        app,
        observed_now_ms: prepared.clock.now().wall_ms(),
    };
    assert!(hub_net::PairingGovernanceProvider::accept_activation(&provider, &activation).await);
    let authority = app
        .current_manifest_authority(authorized.account_id())
        .unwrap();
    let generation = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.initiator.device_id())
        .unwrap()
        .generations
        .last()
        .unwrap();
    assert!(generation.active);
    assert!(!generation.pending);
    assert_eq!(
        generation.activation_id,
        Some(activation.unsigned.governance_op_id)
    );
    assert_eq!(
        generation.selected_authorization_id,
        Some(bundle.authorization_operation_id)
    );
    assert!(
        authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| device.device_id == fixture.initiator.device_id()
                && device.device_generation == fixture.initiator.generation())
    );
    prepared
}

fn append_target_revoke(app: &HubApp, fixture: &Fixture) {
    let operations = governance_operations(app, fixture.root.account_id());
    let complete = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let snapshot = complete.authority_snapshot().unwrap();
    let manifest = snapshot.manifest();
    let height = complete
        .reduction()
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .unwrap()
        .checked_add(1)
        .unwrap();
    let parents =
        GovernanceRefs::new(manifest.id_body.governance_heads.clone().into_inner()).unwrap();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.initiator.device_id(),
            fixture.initiator.generation(),
            0,
            None,
            parents,
            height,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&revoke, manifest.id_body.governance_heads.as_slice())
        .unwrap();
}

/// Both manifest changes committed, but the last reply was lost. Recovery
/// must still serve that exact activation while route publication is down.
#[tokio::test]
async fn recovery_after_activation_does_not_require_republishing_the_approver() {
    use hub_core::governance::DeviceActivatedPayload;
    use hub_core::pairing_recovery::PairingRecoveryDeviceSelector;
    use hub_crypto::prepare_pairing_recovery_request;
    use hub_net::{
        AuthenticatedTransportPeer, DeviceCatalogService, DeviceCatalogServiceError,
        PairingAccountHandler, PairingRecoveryClient,
    };

    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_governance(&app, &fixture);
    let account_id = fixture.root.account_id();
    let proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    let clock = FixedClock::new(PairingNow::new(2, 0));
    let approval = PairingApprovalUseCases::with_clock(&app, clock.clone());
    let received = ReceivedPairingAuthorization {
        transcript: fixture.transcript.clone(),
        proposal: verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap(),
        clock: Arc::new(clock),
        confirmed: crate::pairing_comparison::confirmed_for_test(),
    };
    let ceremony = approval.prepare_root_authorization(received).unwrap();
    let (authorized, root) = approval
        .authorize_with_root(unlock_root_session(), ceremony)
        .unwrap();
    assert_pending_authorization(&app, &fixture, &authorized);
    let delivery = approval
        .prepare_bootstrap(Arc::clone(&fixture.approver), &authorized)
        .unwrap();
    let bundle = delivery.source.bundle();
    let activation = fixture
        .initiator
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                device_id: fixture.initiator.device_id(),
                device_generation: fixture.initiator.generation(),
                authorization_op_id: bundle.authorization_operation_id,
                bootstrap_hash: delivery.source.bootstrap_hash(),
            },
            GovernanceRefs::new(vec![bundle.authorization_operation_id]).unwrap(),
            bundle
                .authorization_operation
                .unsigned
                .id_body
                .logical_height
                + 1,
        )
        .unwrap();
    let active =
        crate::pairing_activation::accept_pairing_activation(app.store(), &activation).unwrap();
    app.install_current_authority(&active).unwrap();
    assert_ne!(
        active.manifest().manifest_id,
        authorized.manifest().manifest_id
    );
    assert!(matches!(
        approval
            .withdraw_abandoned_pairing(root, &authorized)
            .await
            .unwrap(),
        super::AbandonedPairingWithdrawal::Activated
    ));
    let endpoint = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    // This source has current governance and keys, but no local publication.
    let ingress = crate::PairingRecoveryIngress::new(
        Arc::clone(&app),
        Arc::clone(&fixture.approver),
        endpoint.clone(),
    );
    let source = PairingRecoveryDeviceSelector {
        account_id,
        device_id: fixture.approver.device_id(),
        device_generation: fixture.approver.generation(),
    };
    // The joiner's first signed catalog describes the activation it installed.
    // Advance the source while that request is in flight.
    let request = fixture
        .initiator
        .sign_catalog_request(hub_core::device_catalog::CatalogRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            requester_device_id: fixture.initiator.device_id(),
            requester_device_generation: fixture.initiator.generation(),
            requester_manifest_id: active.manifest().manifest_id,
            initiator_endpoint_id: fixture.transcript.offer.initiator_endpoint_id,
            responder_endpoint_id: fixture.transcript.challenge.approver_endpoint_id,
            request_nonce: hub_core::wire::CatalogRequestNonce::from_bytes([77; 32]),
            limit: 256,
        })
        .unwrap();
    let proof = active
        .for_catalog_request(&fixture.initiator, request.request_id)
        .unwrap();
    append_unrelated_pending_authorization(&app, &fixture);
    let current = app.current_manifest_authority(account_id).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), current.operations())
        .unwrap();
    app.store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(current.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    app.rebuild_account_view(account_id).unwrap();
    let catalogs = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&app),
        Arc::clone(&fixture.approver),
        current.manifest().clone(),
    )
    .unwrap();
    let peer = AuthenticatedTransportPeer::from_endpoint_id(
        fixture.transcript.offer.initiator_endpoint_id,
    );
    assert!(matches!(
        catalogs
            .handle(peer, request, proof.carrier, proof.pages)
            .await,
        Err(DeviceCatalogServiceError::ManifestNotCurrent)
    ));

    // Only the account handler remains. The original pairing session and
    // manifest-refresh handler are both gone.
    let invitations =
        crate::PairingInvitationIngress::new(Arc::new(crate::PairingInvitationRegistry::new(
            EndpointMode::LocalOnly,
            fixture.transcript.challenge.approver_endpoint_id,
        )));
    let router = HubRouterBuilder::new(endpoint.clone())
        .accept_handler(
            HubProtocol::Pairing,
            PairingAccountHandler::new(endpoint.id(), ingress, invitations),
        )
        .unwrap()
        .decline_unserved_protocols()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let before = app.store().governance().frontier(account_id).unwrap();
    for seed in [151, 152] {
        let prepared = prepare_pairing_recovery_request(
            &fixture.initiator,
            &fixture.transcript,
            &proposal,
            source,
            fixture.transcript.challenge.approver_endpoint_id,
            &mut PatternEntropy(seed),
        )
        .unwrap()
        .with_activation(Some(activation.clone()));
        let session = PairingRecoveryClient::new()
            .begin(
                &client,
                router.endpoint().addr(),
                &fixture.initiator,
                prepared,
                fixture.approver.signing_key().public_key(),
                &mut PatternEntropy(seed + 10),
            )
            .await
            .unwrap();
        assert_eq!(
            session.opened().bundle().manifest.decode().unwrap(),
            *current.manifest()
        );
        assert_eq!(
            session.opened().bundle().authorization_operation_id,
            bundle.authorization_operation_id
        );
        session
            .acknowledge(&fixture.initiator, &activation)
            .await
            .unwrap();
        assert_eq!(
            app.store().governance().frontier(account_id).unwrap(),
            before
        );
    }
    assert_eq!(
        app.current_manifest_authority(account_id)
            .unwrap()
            .manifest()
            .id_body
            .active_devices
            .len(),
        2
    );
    client.close().await;
    router.shutdown().await.unwrap();
}

fn unlock_root_session() -> hub_crypto::RootVaultSession {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("pairing-approval-test");
    let record =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(120)).unwrap();
    record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 0)
        .unwrap()
}
