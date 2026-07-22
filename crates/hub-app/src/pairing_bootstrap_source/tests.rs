use std::sync::Arc;

use hub_core::{
    account_governance::{AccountGovernanceRequestUnsigned, assemble_account_governance_pages},
    governance::{
        DeviceAuthorizedPayload, DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_scope_id,
    },
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls},
    pairing_bootstrap::{PairingBootstrapAccountRoute, derive_pairing_bootstrap_hash},
    pairing_recovery::{PairingRecoveryDeviceSelector, PairingRecoveryRequest},
    wire::{AccountGovernanceRequestNonce, DocumentKind, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, PairingRecoveryExporterSecret, create_pairing_recovery_request,
    prepare_pairing_recovery_request, verify_account_governance_page_signature,
};
use hub_net::PairingGovernanceProvider;
use hub_store::DocumentDescriptor;
use hub_viewbase::validate_complete_governance;

use super::{PairingBootstrapSource, PairingBootstrapSourceError};
use crate::pairing_authorization::{
    authorize_prepared_pairing_device, prepare_pairing_authorization,
    tests::{Fixture, PatternEntropy, binding, unlock_root_session},
};

fn authorized_source_fixture() -> (
    Fixture,
    tempfile::TempDir,
    hub_store::Store,
    crate::pairing_authorization::QuarantinedDeviceAuthorization,
) {
    let fixture = Fixture::new();
    let (directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(fixture.verified(), &store).unwrap();
    let authorization =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    (fixture, directory, store, authorization)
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
            version: WireVersion::new(),
            account_id: source.bundle().manifest.id_body.account_id,
            target_manifest_id: source.bundle().manifest.manifest_id,
            target_heads: source.bundle().catch_up.governance_heads.clone(),
            bootstrap_hash: source.bootstrap_hash(),
            requester_device_id: fixture.new_device().device_id(),
            requester_device_generation: fixture.new_device().generation(),
            requester_manifest_id: source.bundle().manifest.manifest_id,
            initiator_endpoint_id: fixture.transcript().offer.initiator_endpoint_id,
            responder_endpoint_id,
            request_nonce: AccountGovernanceRequestNonce::from_bytes([91; 32]),
            limit,
        })
        .unwrap()
}

fn route(epoch: u32, marker: u8) -> PairingBootstrapAccountRoute {
    PairingBootstrapAccountRoute {
        rotation_epoch: epoch,
        mailbox_service_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
        mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
        mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([9; 32]),
        friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
    }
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
        .transport_binding
        .unsigned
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
fn account_route_selection_uses_high_epoch_and_rejects_equal_conflict() {
    let stale_local = route(1, 10);
    let current = route(2, 11);
    assert_eq!(
        super::select_account_route(Some(stale_local), Some(current.clone())).unwrap(),
        Some(current)
    );
    assert!(matches!(
        super::select_account_route(Some(route(2, 12)), Some(route(2, 13))),
        Err(PairingBootstrapSourceError::AccountRouteConflict)
    ));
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
    assert_eq!(bundle.manifest, *authorization.manifest());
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
    let complete = validate_complete_governance(account_id, &assembled.envelopes).unwrap();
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
            binding(fixture.root(), &concurrent, endpoint),
            fixture.mailbox_inbox_id(),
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
    assert_eq!(
        source
            .bundle()
            .source_transport_binding
            .unsigned
            .iroh_endpoint_id,
        endpoint_id
    );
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
    let conflicting_binding = binding(
        fixture.root(),
        fixture.new_device(),
        IrohEndpointId::from_bytes([131; 32]),
    );
    let conflict = fixture
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                version: WireVersion::new(),
                device_id: fixture.new_device().device_id(),
                device_generation: fixture.new_device().generation(),
                signing_public_key: fixture.new_device().signing_key().public_key(),
                encryption_public_key: conflicting_device.encryption_key().public_key(),
                initial_transport_binding: conflicting_binding,
                mailbox_inbox_id: fixture.mailbox_inbox_id(),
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
