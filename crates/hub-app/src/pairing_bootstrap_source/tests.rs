use std::sync::Arc;

use hub_core::{
    account_governance::{AccountGovernanceRequestUnsigned, assemble_account_governance_pages},
    codec::encode_canonical_body,
    governance::{
        DeviceAuthorizedPayload, DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_scope_id,
    },
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes, RelayUrls,
    },
    pairing::PairingPreAuthorizationTranscript,
    pairing_bootstrap::derive_pairing_bootstrap_hash,
    pairing_recovery::{PairingRecoveryDeviceSelector, PairingRecoveryRequest},
    wire::{AccountGovernanceRequestNonce, DocumentKind, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, PairingRecoveryExporterSecret, create_pairing_authorization_proposal,
    create_pairing_recovery_request, prepare_pairing_recovery_request,
    verify_account_governance_page_signature, verify_hub_card,
    verify_pairing_authorization_proposal,
};
use hub_net::PairingGovernanceProvider;
use hub_store::{DocumentDescriptor, HubCardStoreError};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

use super::{PairingBootstrapSource, PairingBootstrapSourceError};
use crate::pairing_authorization::{
    authorize_prepared_pairing_device, prepare_pairing_authorization,
    tests::{Fixture, PatternEntropy, unlock_root_session},
};

fn authorized_source_fixture() -> (
    Fixture,
    tempfile::TempDir,
    hub_store::Store,
    crate::pairing_authorization::QuarantinedDeviceAuthorization,
) {
    let fixture = Fixture::new();
    let (directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(
        fixture.verified(),
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let authorization =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    (fixture, directory, store, authorization)
}

fn approver_route(fixture: &Fixture) -> DeviceRouteEnvelope {
    fixture
        .approver()
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: fixture.root().account_id(),
            device_id: fixture.approver().device_id(),
            device_generation: fixture.approver().generation(),
            route_generation: 1,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn authorized_source_fixture_with_route(
    tamper_route_body: bool,
) -> (
    Fixture,
    tempfile::TempDir,
    hub_store::Store,
    crate::pairing_authorization::QuarantinedDeviceAuthorization,
    PairingPreAuthorizationTranscript,
) {
    let fixture = Fixture::new();
    let mut route = approver_route(&fixture);
    if tamper_route_body {
        route.unsigned.issued_at_ms += 1;
    }
    let mut transcript = fixture.transcript().clone();
    transcript.challenge.approver_route = Some(route);
    let proposal =
        create_pairing_authorization_proposal(fixture.new_device(), &transcript, None).unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &transcript).unwrap();
    let (directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(
        &verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let authorization =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    (fixture, directory, store, authorization, transcript)
}

fn request(
    source: &PairingBootstrapSource,
    fixture: &Fixture,
    responder_endpoint_id: IrohEndpointId,
) -> hub_core::account_governance::AccountGovernanceRequest {
    request_with_limit(
        source,
        fixture,
        responder_endpoint_id,
        source.bundle().catch_up.governance_page_records,
    )
}

fn request_with_limit(
    source: &PairingBootstrapSource,
    fixture: &Fixture,
    responder_endpoint_id: IrohEndpointId,
    limit: u16,
) -> hub_core::account_governance::AccountGovernanceRequest {
    fixture
        .new_device()
        .sign_account_governance_request(AccountGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: source
                .bundle()
                .manifest
                .decode()
                .unwrap()
                .id_body
                .account_id,
            target_manifest_id: source.bundle().manifest.decode().unwrap().manifest_id,
            target_heads: source.bundle().catch_up.governance_heads.clone(),
            bootstrap_hash: source.bootstrap_hash(),
            requester_device_id: fixture.new_device().device_id(),
            requester_device_generation: fixture.new_device().generation(),
            requester_manifest_id: source.bundle().manifest.decode().unwrap().manifest_id,
            initiator_endpoint_id: fixture.transcript().offer.initiator_endpoint_id,
            responder_endpoint_id,
            request_nonce: AccountGovernanceRequestNonce::from_bytes([91; 32]),
            limit,
        })
        .unwrap()
}

fn current_card(
    authorization: &crate::pairing_authorization::QuarantinedDeviceAuthorization,
    signer: &DeviceKeyBundle,
    rotation_epoch: u32,
    route_time_offset: u8,
) -> (
    ValidatedManifest,
    hub_crypto::CryptographicallyVerifiedHubCard,
) {
    let manifest = authorization.manifest();
    let mut operations = authorization.governance().operations().to_vec();
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(operations).unwrap(),
        checkpoint: None,
    };
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest, proof.governance_operations.as_slice())
        .unwrap();
    let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == signer.device_id() && entry.device_generation == signer.generation()
        })
        .unwrap();
    let card = signer
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch,
            signer_device_id: signer.device_id(),
            signer_device_generation: signer.generation(),
            signer_public_key: signer.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: Some(
                signer
                    .sign_device_route(DeviceRouteUnsigned {
                        version: WireVersion::new(),
                        account_id: manifest.id_body.account_id,
                        device_id: signer.device_id(),
                        device_generation: signer.generation(),
                        route_generation: u64::from(rotation_epoch),
                        issued_at_ms: 1_000 + u64::from(route_time_offset),
                        expires_at_ms: 2_000 + u64::from(route_time_offset),
                        hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                        direct_addresses: DeviceRouteDirectAddresses::default(),
                        relay_urls: RelayUrls::default(),
                        ext: Default::default(),
                    })
                    .unwrap(),
            ),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        })
        .unwrap();
    let verified = verify_hub_card(&card, &hub_crypto::TestValidatedManifest(manifest)).unwrap();
    (validated, verified)
}

fn source_endpoint(
    authorization: &crate::pairing_authorization::QuarantinedDeviceAuthorization,
    source: &DeviceKeyBundle,
) -> IrohEndpointId {
    authorization
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == source.device_id() && entry.device_generation == source.generation()
        })
        .unwrap()
        .iroh_endpoint_id
}

fn recovery_request(
    fixture: &Fixture,
    source: &DeviceKeyBundle,
    source_endpoint_id: IrohEndpointId,
) -> PairingRecoveryRequest {
    let prepared = prepare_pairing_recovery_request(
        fixture.new_device(),
        fixture.transcript(),
        fixture.verified().proposal(),
        PairingRecoveryDeviceSelector {
            account_id: fixture.root().account_id(),
            device_id: source.device_id(),
            device_generation: source.generation(),
        },
        source_endpoint_id,
        &mut PatternEntropy(120),
    )
    .unwrap();
    create_pairing_recovery_request(
        fixture.new_device(),
        prepared,
        &PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
    )
    .unwrap()
}

#[test]
fn newer_cached_card_never_supplies_or_overrides_pairing_bootstrap_route() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let (manifest, cached) = current_card(&authorization, fixture.approver(), 2, 70);
    store.hub_cards().put(&manifest, &cached).unwrap();
    let source = PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    assert!(source.bundle().account_route.is_none());

    let (_, local) = current_card(&authorization, fixture.approver(), 1, 71);
    store
        .hub_cards()
        .put_current_local_route(&manifest, &local)
        .unwrap();
    let source = PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    assert!(source.bundle().account_route.is_none());
}

#[test]
fn authorized_manifest_accepts_authentic_approver_route_after_manifest_change() {
    let (fixture, _directory, store, authorization, transcript) =
        authorized_source_fixture_with_route(false);
    assert_ne!(
        fixture.transcript().challenge.approver_manifest_id,
        authorization.manifest().manifest_id
    );
    assert!(
        authorization
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| entry.device_id != fixture.new_device().device_id())
    );
    let source = PairingBootstrapSource::prepare(
        &authorization,
        transcript,
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    let generation = source
        .governance
        .complete()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.new_device().device_id())
        .unwrap()
        .generations
        .last()
        .unwrap();
    assert!(generation.pending);
    assert!(!generation.active);
    assert_eq!(generation.activation_id, None);
    assert_eq!(
        generation.selected_authorization_id,
        Some(authorization.operation().unsigned.governance_op_id)
    );
    assert_eq!(
        authorization
            .operation()
            .unsigned
            .id_body
            .action_schema_version,
        2
    );
    let target = source.bundle().authorized_target().unwrap();
    assert_eq!(
        target.signing_public_key,
        fixture.new_device().signing_key().public_key()
    );
    assert_eq!(
        target.encryption_public_key,
        fixture.new_device().encryption_key().public_key()
    );
    assert_eq!(
        target.iroh_endpoint_id,
        fixture.transcript().offer.initiator_endpoint_id
    );
}

#[test]
fn authorized_manifest_rejects_tampered_approver_route_signature() {
    let (fixture, _directory, store, authorization, transcript) =
        authorized_source_fixture_with_route(true);

    assert!(matches!(
        PairingBootstrapSource::prepare(
            &authorization,
            transcript,
            Arc::clone(fixture.approver()),
            &store,
        ),
        Err(PairingBootstrapSourceError::ApproverMismatch)
    ));
}

#[test]
fn authorized_manifest_accepts_missing_optional_approver_route() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    assert!(fixture.transcript().challenge.approver_route.is_none());

    PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
}

#[test]
fn conflicting_cached_routes_do_not_install_mailbox_pairing_state() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let (manifest, local) = current_card(&authorization, fixture.approver(), 1, 80);
    store
        .hub_cards()
        .put_current_local_route(&manifest, &local)
        .unwrap();
    let (_, first_cached) = current_card(&authorization, fixture.approver(), 2, 81);
    let (_, conflicting_cached) = current_card(&authorization, fixture.approver(), 2, 82);
    store.hub_cards().put(&manifest, &first_cached).unwrap();
    assert!(matches!(
        store.hub_cards().put(&manifest, &conflicting_cached),
        Err(HubCardStoreError::RouteGenerationConflicted { .. })
    ));

    let source = PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    assert!(source.bundle().account_route.is_none());
}

#[tokio::test]
async fn authorization_builds_exact_bundle_hints_and_complete_signed_pages() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let account_id = fixture.root().account_id();
    let body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let descriptor = DocumentDescriptor::new(account_id, body.clone()).unwrap();
    store
        .documents()
        .compare_and_replace(&descriptor, None, &[[71; 32]], b"durable-account-document")
        .unwrap();

    let source = PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    let bundle = source.bundle();
    assert_eq!(bundle.session_id, authorization.session_id());
    assert_eq!(bundle.transcript_digest, authorization.transcript_digest());
    assert_eq!(bundle.authorization_operation, *authorization.operation());
    assert_eq!(bundle.manifest.decode().unwrap(), *authorization.manifest());
    assert_eq!(bundle.catch_up.governance_page_records, 512);
    assert_eq!(bundle.catch_up.document_catalog_page_records, 256);
    assert!(bundle.catch_up.require_complete_governance);
    assert!(bundle.catch_up.require_complete_document_catalog);
    assert_eq!(bundle.document_hints.len(), 1);
    let hint = &bundle.document_hints.as_slice()[0];
    assert_eq!(hint.document_id, descriptor.document_id);
    assert_eq!(hint.document.account.as_ref(), Some(&body));
    assert_eq!(hint.heads.as_slice(), &[[71; 32]]);
    assert_eq!(
        source.bootstrap_hash(),
        derive_pairing_bootstrap_hash(bundle).unwrap()
    );

    let signed_request = request(
        &source,
        &fixture,
        fixture.transcript().challenge.approver_endpoint_id,
    );
    let pages = source.governance_pages(&signed_request).await.unwrap();
    assert_eq!(pages.len(), 1);
    for page in &pages {
        assert!(page.unsigned.envelopes.len() <= 512);
        verify_account_governance_page_signature(
            fixture.approver().signing_key().public_key(),
            page,
        )
        .unwrap();
    }
    let assembled = assemble_account_governance_pages(&signed_request, &pages).unwrap();
    let complete =
        validate_complete_governance(account_id, assembled.envelopes.as_slice()).unwrap();
    assert_eq!(
        complete.authority_snapshot().unwrap().manifest(),
        authorization.manifest()
    );

    let sparse_request = request_with_limit(
        &source,
        &fixture,
        fixture.transcript().challenge.approver_endpoint_id,
        1,
    );
    assert!(source.governance_pages(&sparse_request).await.is_none());
}

#[tokio::test]
async fn stale_frontier_foreign_approver_and_tampered_request_fail_closed() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let foreign = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap());
    assert!(matches!(
        PairingBootstrapSource::prepare(
            &authorization,
            fixture.transcript().clone(),
            Arc::clone(&foreign),
            &store,
        ),
        Err(PairingBootstrapSourceError::ApproverMismatch)
    ));

    let source = PairingBootstrapSource::prepare(
        &authorization,
        fixture.transcript().clone(),
        Arc::clone(fixture.approver()),
        &store,
    )
    .unwrap();
    let wrong_endpoint_request = request(&source, &fixture, IrohEndpointId::from_bytes([92; 32]));
    assert!(
        source
            .governance_pages(&wrong_endpoint_request)
            .await
            .is_none()
    );
    let mut tampered = request(
        &source,
        &fixture,
        fixture.transcript().challenge.approver_endpoint_id,
    );
    tampered.unsigned.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([93; 32]);
    assert!(source.governance_pages(&tampered).await.is_none());

    let concurrent = DeviceKeyBundle::generate(1, &mut PatternEntropy(110)).unwrap();
    let endpoint = IrohEndpointId::from_bytes([111; 32]);
    let operation = fixture
        .root()
        .authorize_device(
            &concurrent,
            endpoint,
            GovernanceRefs::new(
                authorization
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            3,
        )
        .unwrap();
    store
        .governance()
        .append(
            &operation,
            authorization.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();
    assert!(matches!(
        PairingBootstrapSource::prepare(
            &authorization,
            fixture.transcript().clone(),
            Arc::clone(fixture.approver()),
            &store,
        ),
        Err(PairingBootstrapSourceError::GovernanceFrontierMismatch)
    ));
}

#[tokio::test]
async fn recovery_uses_alternate_active_source_for_bundle_and_governance_pages() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let source_device = Arc::clone(fixture.current_source());
    let endpoint_id = source_endpoint(&authorization, &source_device);
    let recovery = recovery_request(&fixture, &source_device, endpoint_id);
    let source =
        PairingBootstrapSource::prepare_recovery(&recovery, Arc::clone(&source_device), &store)
            .unwrap();

    assert_eq!(
        source.bundle().authorization_operation,
        *authorization.operation()
    );
    assert_eq!(source.bundle().source_endpoint_id, endpoint_id);
    let signed_request = request(&source, &fixture, endpoint_id);
    let pages = source.governance_pages(&signed_request).await.unwrap();
    for page in pages {
        verify_account_governance_page_signature(source_device.signing_key().public_key(), &page)
            .unwrap();
    }
}

#[test]
fn recovery_rejects_non_active_source_and_wrong_source_endpoint() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let active_source = Arc::clone(fixture.current_source());
    let endpoint_id = source_endpoint(&authorization, &active_source);
    let wrong_endpoint = recovery_request(
        &fixture,
        &active_source,
        IrohEndpointId::from_bytes([122; 32]),
    );
    assert!(matches!(
        PairingBootstrapSource::prepare_recovery(
            &wrong_endpoint,
            Arc::clone(&active_source),
            &store
        ),
        Err(PairingBootstrapSourceError::SourceMismatch)
    ));

    let inactive_source = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(123)).unwrap());
    let inactive_request = recovery_request(
        &fixture,
        &inactive_source,
        IrohEndpointId::from_bytes([124; 32]),
    );
    assert!(matches!(
        PairingBootstrapSource::prepare_recovery(&inactive_request, inactive_source, &store),
        Err(PairingBootstrapSourceError::SourceMismatch)
    ));
    assert_ne!(endpoint_id, IrohEndpointId::from_bytes([122; 32]));
}

#[test]
fn recovery_rejects_non_selected_conflicting_target_authorization() {
    let (fixture, _directory, store, authorization) = authorized_source_fixture();
    let source_device = Arc::clone(fixture.current_source());
    let endpoint_id = source_endpoint(&authorization, &source_device);
    let recovery = recovery_request(&fixture, &source_device, endpoint_id);
    let conflicting_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(130)).unwrap();
    let conflict = fixture
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: fixture.new_device().device_id(),
                device_generation: fixture.new_device().generation(),
                signing_public_key: fixture.new_device().signing_key().public_key(),
                encryption_public_key: conflicting_device.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([131; 32]),
            },
            GovernanceRefs::new(vec![fixture.current_head()]).unwrap(),
            authorization.operation().unsigned.id_body.logical_height,
        )
        .unwrap();
    store
        .governance()
        .append(
            &conflict,
            authorization.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();

    let result = PairingBootstrapSource::prepare_recovery(&recovery, source_device, &store);
    assert!(
        matches!(
        &result,
        Err(PairingBootstrapSourceError::Authorization(
            crate::pairing_authorization::PairingRootAuthorizationError::DeviceGenerationConflict
        ))),
        "{result:?}"
    );
}
