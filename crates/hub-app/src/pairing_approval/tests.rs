use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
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

mod hard_milestone;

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
    .manifest;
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
        .request_authorization(&endpoint, destination.clone(), fixture.transcript.clone())
        .await
        .unwrap();
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();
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

    let account_document = add_account_document(&approver_app, &fixture, authorized.account_id());
    approver_app
        .rebuild_account(
            authorized.account_id(),
            std::slice::from_ref(&account_document.body),
            &hub_viewbase::ExternalContactEvidenceCatalog::empty(),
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
        installed_before_retry.bundle.manifest.manifest_id,
        report.manifest_id
    );
    assert_eq!(
        installed_before_retry.bundle.authorization_operation_id,
        report.authorization_operation_id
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
    assert_eq!(
        fetched.manifests(),
        std::slice::from_ref(&pre_pairing_manifest)
    );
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
    append_target_revoke(
        &approver_app,
        &fixture,
        &installed_before_retry.bundle.manifest,
    );
    append_target_revoke(
        &new_device_app,
        &fixture,
        &installed_before_retry.bundle.manifest,
    );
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
    };

    clock.set(PairingNow::new(0, 426_000));
    let prepared = approval.prepare_root_authorization(received).unwrap();
    approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();
}

#[test]
fn stable_authorization_admits_valid_initial_route_after_commit() {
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
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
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

#[test]
fn expired_initial_route_does_not_block_stable_authorization() {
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
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    clock.set(PairingNow::new(10_000, 0));
    approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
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

#[test]
fn forged_initial_route_does_not_block_stable_authorization() {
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
    };

    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();

    assert_eq!(
        governance_operations(&approver_app, fixture.root.account_id()).len(),
        2
    );
    assert!(
        authorized
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == fixture.initiator.device_id()
                    && entry.device_generation == fixture.initiator.generation()
            })
    );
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
    };
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let authorized = approval
        .authorize_with_root(unlock_root_session(), prepared)
        .unwrap();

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

fn initial_route(fixture: &Fixture, expires_at_ms: u64) -> hub_core::manifest::DeviceRouteEnvelope {
    fixture
        .initiator
        .sign_device_route(DeviceRouteUnsigned {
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
    let local = fixture.approver.prove_locally_authored(&operation).unwrap();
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
        version: WireVersion::new(),
        manifest: manifest.authority_snapshot().unwrap().manifest().clone(),
        governance_operations: GovernanceProofOperations::new(governance).unwrap(),
        checkpoint: None,
    };
    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap()
}

fn governance_operations(
    app: &HubApp,
    account_id: hub_core::ids::AccountId,
) -> Vec<hub_core::governance::RootGovernanceEnvelope> {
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

fn append_target_revoke(
    app: &HubApp,
    fixture: &Fixture,
    manifest: &hub_core::manifest::DeviceManifest,
) {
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
            2,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&revoke, manifest.id_body.governance_heads.as_slice())
        .unwrap();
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
