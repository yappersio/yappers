#[path = "support/pairing_activation.rs"]
mod pairing_activation;
#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned,
        AccountGovernanceRequestUnsigned, AccountGovernanceTargetHeads,
        derive_account_governance_closure_id,
    },
    bounded::BoundedString,
    codec::{CanonicalBody, decode_canonical_body},
    control::PairingBody,
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_document_id, derive_scope_id,
    },
    ids::{GovernanceOpId, IrohEndpointId, PairingSessionId},
    limits::{
        DEVICE_SYNC_CONTROL_BODY_BYTES, DIRECT_ADDRESS_STRING_BYTES,
        PAIRING_BOOTSTRAP_BUNDLE_BYTES, PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES,
        PAIRING_BOOTSTRAP_CONFIRMATION_BYTES, PAIRING_BOOTSTRAP_ENVELOPE_BYTES,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceRouteDirectAddresses,
        DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
        derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapCiphertext,
        PairingBootstrapConfirmation, PairingBootstrapDocumentHint, PairingBootstrapDocuments,
        PairingBootstrapEnvelope, derive_pairing_bootstrap_hash,
    },
    wire::{
        AccountGovernanceRequestNonce, DocumentKind, Ed25519Signature, PairingCarrierKind,
        PairingConfirmationCiphertext, PairingMode, PairingNonce, PairingTranscriptDigest,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    RootSigningKey, open_pairing_bootstrap, open_pairing_bootstrap_confirmation,
    seal_pairing_bootstrap, seal_pairing_bootstrap_confirmation, verify_account_governance_pages,
    verify_account_governance_pages_for_bootstrap,
};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/pairing-bootstrap-vectors.txt");

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[test]
fn bootstrap_and_open_confirmation_are_bound_and_root_free() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let (envelope, confirmation) = bootstrap_vector_fixture(&fixture, &secret, &exporter);
    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    assert_eq!(opened.bundle(), &fixture.bundle);

    assert_eq!(
        PairingBody::from_bootstrap_envelope(&fixture.transcript, &envelope)
            .unwrap()
            .decode_bootstrap_envelope_for(&fixture.transcript)
            .unwrap(),
        envelope
    );
    let mut wrong_session_envelope = envelope.clone();
    wrong_session_envelope.session_id = PairingSessionId::from_bytes([97; 16]);
    assert!(
        PairingBody::from_bootstrap_envelope(&fixture.transcript, &wrong_session_envelope).is_err()
    );
    let mut wrong_digest_envelope = envelope.clone();
    wrong_digest_envelope.transcript_digest = PairingTranscriptDigest::from_bytes([96; 32]);
    assert!(
        PairingBody::from_bootstrap_envelope(&fixture.transcript, &wrong_digest_envelope).is_err()
    );
    assert_eq!(
        PairingBody::from_bootstrap_confirmation_for_envelope(
            &fixture.transcript,
            &envelope,
            &confirmation,
        )
        .unwrap()
        .decode_bootstrap_confirmation_for_envelope(&fixture.transcript, &envelope)
        .unwrap(),
        confirmation
    );
    let mut swapped_confirmation = confirmation.clone();
    swapped_confirmation.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([98; 32]);
    assert!(
        PairingBody::from_bootstrap_confirmation_for_envelope(
            &fixture.transcript,
            &envelope,
            &swapped_confirmation,
        )
        .is_err()
    );
    assert_ne!(confirmation.encapsulation, envelope.encapsulation);
    open_pairing_bootstrap_confirmation(
        fixture.approver.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
        &confirmation,
    )
    .unwrap();
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &confirmation,
        )
        .is_err()
    );

    let mut tampered = confirmation.clone();
    let mut bytes = *tampered.ciphertext.as_bytes();
    bytes[0] ^= 1;
    tampered.ciphertext = PairingConfirmationCiphertext::from_bytes(bytes);
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &tampered,
        )
        .is_err()
    );

    let vectors = parse_vectors(GOLDEN);
    assert_eq!(
        vectors["bootstrap-hash"],
        envelope.bootstrap_hash.as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-encapsulation"],
        envelope.encapsulation.as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-ciphertext-hash"],
        blake3::hash(envelope.ciphertext.as_slice()).as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-envelope-hash"],
        blake3::hash(&encode_canonical_body(&envelope).unwrap()).as_bytes()
    );
    assert_eq!(
        vectors["confirmation-encapsulation"],
        confirmation.encapsulation.as_bytes()
    );
    assert_eq!(
        vectors["confirmation-ciphertext"],
        confirmation.ciphertext.as_bytes()
    );
    assert_eq!(
        vectors["confirmation-body-hash"],
        blake3::hash(&encode_canonical_body(&confirmation).unwrap()).as_bytes()
    );

    let encoded = encode_canonical_body(&fixture.bundle).unwrap();
    let mnemonic = bip39::Mnemonic::parse(MNEMONIC).unwrap();
    let seed = mnemonic.to_seed_normalized("");
    let (_, hkdf) = hkdf::Hkdf::<sha2::Sha256>::extract(Some(b"hub.account-root.v1"), &seed);
    let mut root_seed = [0_u8; 32];
    hkdf.expand(b"m/hub/1/account-root", &mut root_seed)
        .unwrap();
    assert!(
        !encoded
            .windows(MNEMONIC.len())
            .any(|window| window == MNEMONIC.as_bytes())
    );
    assert!(!encoded.windows(seed.len()).any(|window| window == seed));
    assert!(
        !encoded
            .windows(root_seed.len())
            .any(|window| window == root_seed)
    );
    assert!(!format!("{:?}", envelope).contains("ciphertext"));
}

#[test]
fn bootstrap_rejects_secret_exporter_binding_and_ciphertext_swaps() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &secret,
        &exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();

    let wrong_secret = PairingSessionSecret::from_bytes([72; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &wrong_secret,
            &exporter,
            &fixture.transcript,
            &envelope
        )
        .is_err()
    );
    let wrong_exporter = PairingExporterSecret::try_from_bytes([73; 32]).unwrap();
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &wrong_exporter,
            &fixture.transcript,
            &envelope
        )
        .is_err()
    );

    assert!(
        open_pairing_bootstrap(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
        )
        .is_err()
    );

    let mut wrong_transcript = fixture.transcript.clone();
    wrong_transcript.offer.initiator_nonce = PairingNonce::from_bytes([79; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &wrong_transcript,
            &envelope,
        )
        .is_err()
    );

    let mut changed = envelope.clone();
    changed.authorization_operation_id = GovernanceOpId::from_bytes([74; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed
        )
        .is_err()
    );

    let mut changed_hash = envelope.clone();
    changed_hash.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([75; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed_hash,
        )
        .is_err()
    );

    let mut changed_encapsulation = envelope.clone();
    changed_encapsulation.encapsulation = hub_core::wire::HpkeEncapsulation::from_bytes([76; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed_encapsulation,
        )
        .is_err()
    );

    let mut changed = envelope.clone();
    let mut ciphertext = changed.ciphertext.clone().into_inner();
    ciphertext[0] ^= 1;
    changed.ciphertext = PairingBootstrapCiphertext::new(ciphertext).unwrap();
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed
        )
        .is_err()
    );

    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    let confirmation = seal_pairing_bootstrap_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        &opened,
        &pairing_activation::pairing_activation(&fixture.initiator, &fixture.bundle, 2),
        &mut PatternEntropy(90),
    )
    .unwrap();
    let mut reflected = confirmation.clone();
    reflected.encapsulation = envelope.encapsulation;
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &reflected,
        )
        .is_err()
    );
    let mut changed_confirmation_hash = confirmation;
    changed_confirmation_hash.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([77; 32]);
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &changed_confirmation_hash,
        )
        .is_err()
    );
}

#[test]
fn bootstrap_rejects_forged_recovery_source_binding() {
    let fixture = Fixture::new();
    let mut forged = fixture.bundle.clone();
    forged.source_route.as_mut().unwrap().device_signature = Ed25519Signature::from_bytes([0; 64]);

    assert!(
        seal_pairing_bootstrap(
            &PairingSessionSecret::from_bytes([70; 32]),
            &PairingExporterSecret::try_from_bytes([71; 32]).unwrap(),
            &fixture.transcript,
            &forged,
            &mut PatternEntropy(80),
        )
        .is_err()
    );
}

#[test]
fn bootstrap_requires_complete_bounded_catch_up_scans() {
    let fixture = Fixture::new();
    let mut incomplete = fixture.bundle.clone();
    incomplete.catch_up.require_complete_governance = false;
    assert!(incomplete.validate_shape().is_err());

    let mut oversized = fixture.bundle.clone();
    oversized.catch_up.governance_page_records = 513;
    assert!(oversized.validate_shape().is_err());

    let account = fixture.bundle.manifest.decode().unwrap().id_body.account_id;
    let id_body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let hint = PairingBootstrapDocumentHint {
        document_id: derive_document_id(&id_body).unwrap(),
        document: SyncDocumentDescriptor::account(id_body),
        heads: SyncHeads::new(Vec::new()).unwrap(),
    };
    assert!(PairingBootstrapDocuments::new(vec![hint.clone(); 256]).is_ok());
    assert!(PairingBootstrapDocuments::new(vec![hint; 257]).is_err());

    assert_eq!(
        PairingBootstrapBundle::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_BUNDLE_BYTES
    );
    assert_eq!(
        PairingBootstrapEnvelope::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_ENVELOPE_BYTES
    );
    assert_eq!(
        PairingBootstrapConfirmation::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_CONFIRMATION_BYTES
    );
    assert!(
        PairingBootstrapCiphertext::new(vec![0; PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES + 1]).is_err()
    );
    assert!(
        decode_canonical_body::<PairingBootstrapBundle>(&vec![
            0;
            PAIRING_BOOTSTRAP_BUNDLE_BYTES + 1
        ])
        .is_err()
    );
    assert!(
        decode_canonical_body::<PairingBootstrapEnvelope>(&vec![
            0;
            PAIRING_BOOTSTRAP_ENVELOPE_BYTES
                + 1
        ])
        .is_err()
    );
    assert_eq!(PairingBody::MAX_BODY_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES);
    assert!(
        decode_canonical_body::<PairingBody>(&vec![0; DEVICE_SYNC_CONTROL_BODY_BYTES + 1]).is_err()
    );
}

#[test]
fn opened_bootstrap_binds_verified_governance_closure_and_device_selectors() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &secret,
        &exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    let heads = AccountGovernanceTargetHeads::new(
        fixture
            .bundle
            .catch_up
            .governance_heads
            .clone()
            .into_inner(),
    )
    .unwrap();
    let request = fixture
        .initiator
        .sign_account_governance_request(AccountGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: fixture.bundle.manifest.decode().unwrap().id_body.account_id,
            target_manifest_id: fixture.bundle.manifest.decode().unwrap().manifest_id,
            target_heads: heads.clone(),
            bootstrap_hash: envelope.bootstrap_hash,
            requester_device_id: fixture.initiator.device_id(),
            requester_device_generation: fixture.initiator.generation(),
            requester_manifest_id: fixture.bundle.manifest.decode().unwrap().manifest_id,
            initiator_endpoint_id: fixture.transcript.offer.initiator_endpoint_id,
            responder_endpoint_id: fixture.transcript.challenge.approver_endpoint_id,
            request_nonce: AccountGovernanceRequestNonce::from_bytes([81; 32]),
            limit: 512,
        })
        .unwrap();
    assert_eq!(
        PairingBody::from_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &envelope,
            &fixture.bundle,
            &request,
        )
        .unwrap()
        .decode_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &envelope,
            &fixture.bundle,
        )
        .unwrap(),
        request
    );
    let mut swapped_envelope = envelope.clone();
    swapped_envelope.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([99; 32]);
    assert!(
        PairingBody::from_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &swapped_envelope,
            &fixture.bundle,
            &request,
        )
        .is_err()
    );
    let mut wrong_limit_unsigned = request.unsigned.clone();
    wrong_limit_unsigned.limit = 511;
    let wrong_limit_request = fixture
        .initiator
        .sign_account_governance_request(wrong_limit_unsigned)
        .unwrap();
    assert!(
        PairingBody::from_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &envelope,
            &fixture.bundle,
            &wrong_limit_request,
        )
        .is_err()
    );
    let mut swapped_operation_envelope = envelope.clone();
    swapped_operation_envelope.authorization_operation_id = GovernanceOpId::from_bytes([95; 32]);
    assert!(
        PairingBody::from_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &swapped_operation_envelope,
            &fixture.bundle,
            &request,
        )
        .is_err()
    );
    let mut wrong_target_unsigned = request.unsigned.clone();
    wrong_target_unsigned.target_manifest_id = hub_core::ids::ManifestId::from_bytes([94; 32]);
    wrong_target_unsigned.requester_manifest_id = wrong_target_unsigned.target_manifest_id;
    let wrong_target_request = fixture
        .initiator
        .sign_account_governance_request(wrong_target_unsigned)
        .unwrap();
    assert!(
        PairingBody::from_account_governance_request_for_bootstrap(
            &fixture.transcript,
            &envelope,
            &fixture.bundle,
            &wrong_target_request,
        )
        .is_err()
    );
    let mut governance = fixture.governance.clone();
    governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
        fixture.bundle.manifest.decode().unwrap().id_body.account_id,
        &governance,
    )
    .unwrap();
    let closure = AccountGovernanceClosureBody::from_evidence(
        request.unsigned.account_id,
        request.unsigned.target_manifest_id,
        heads,
        request.unsigned.bootstrap_hash,
        &evidence,
    )
    .unwrap();
    let page = fixture
        .approver
        .sign_account_governance_page(AccountGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: request.unsigned.account_id,
            target_manifest_id: request.unsigned.target_manifest_id,
            target_heads: request.unsigned.target_heads.clone(),
            bootstrap_hash: request.unsigned.bootstrap_hash,
            responder_device_id: fixture.approver.device_id(),
            responder_device_generation: fixture.approver.generation(),
            responder_manifest_id: fixture.bundle.manifest.decode().unwrap().manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_account_governance_closure_id(&closure).unwrap(),
            closure,
            page_index: 0,
            envelopes: AccountGovernancePageEnvelopes::new(governance).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    assert_eq!(
        PairingBody::from_account_governance_page_for_request(
            &fixture.transcript,
            &request,
            &page,
        )
            .unwrap()
            .decode_account_governance_page_for_request(&fixture.transcript, &request)
            .unwrap(),
        page
    );
    let mut other_request_unsigned = request.unsigned.clone();
    other_request_unsigned.request_nonce = AccountGovernanceRequestNonce::from_bytes([93; 32]);
    let other_request = fixture
        .initiator
        .sign_account_governance_request(other_request_unsigned)
        .unwrap();
    assert!(
        PairingBody::from_account_governance_page_for_request(
            &fixture.transcript,
            &other_request,
            &page,
        )
        .is_err()
    );
    let mut wrong_kind =
        PairingBody::from_account_governance_page_for_request(&fixture.transcript, &request, &page)
            .unwrap();
    wrong_kind.control_kind = PairingCarrierKind::BOOTSTRAP_CONFIRMATION;
    assert!(
        wrong_kind
            .decode_account_governance_page_for_request(&fixture.transcript, &request)
            .is_err()
    );
    verify_account_governance_pages(&opened, &request, std::slice::from_ref(&page)).unwrap();
    verify_account_governance_pages_for_bootstrap(
        &fixture.bundle,
        envelope.bootstrap_hash,
        &request,
        std::slice::from_ref(&page),
    )
    .unwrap();

    assert!(
        verify_account_governance_pages_for_bootstrap(
            &fixture.bundle,
            hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([98; 32]),
            &request,
            std::slice::from_ref(&page),
        )
        .is_err()
    );

    let mut wrong_source_bundle = fixture.bundle.clone();
    let wrong_source = wrong_source_bundle.authorized_target().unwrap();
    wrong_source_bundle.source_device_id = wrong_source.device_id;
    wrong_source_bundle.source_device_generation = wrong_source.device_generation;
    wrong_source_bundle.source_endpoint_id = wrong_source.iroh_endpoint_id;
    wrong_source_bundle.source_route = None;
    // The pending requester is authorized to receive this bootstrap, but cannot
    // serve it. Its selector comes from the selected authorization, not membership.
    assert_eq!(
        wrong_source_bundle.validate_shape(),
        Err(hub_core::codec::CanonicalShapeError::new(
            "pairing source is not active"
        ))
    );
    assert!(derive_pairing_bootstrap_hash(&wrong_source_bundle).is_err());
    assert!(
        verify_account_governance_pages_for_bootstrap(
            &wrong_source_bundle,
            envelope.bootstrap_hash,
            &request,
            std::slice::from_ref(&page),
        )
        .is_err()
    );

    let outsider = DeviceKeyBundle::generate(1, &mut PatternEntropy(95)).unwrap();
    let mut outsider_unsigned = page.unsigned.clone();
    outsider_unsigned.responder_device_id = outsider.device_id();
    outsider_unsigned.responder_device_generation = outsider.generation();
    let outsider_page = outsider
        .sign_account_governance_page(outsider_unsigned)
        .unwrap();
    assert!(verify_account_governance_pages(&opened, &request, &[outsider_page]).is_err());

    let mut wrong_manifest_unsigned = page.unsigned.clone();
    wrong_manifest_unsigned.responder_manifest_id = hub_core::ids::ManifestId::from_bytes([97; 32]);
    let wrong_manifest_page = fixture
        .approver
        .sign_account_governance_page(wrong_manifest_unsigned)
        .unwrap();
    assert!(verify_account_governance_pages(&opened, &request, &[wrong_manifest_page]).is_err());

    let mut bad_operations = page.unsigned.envelopes.clone().into_inner();
    bad_operations[0].signature = hub_core::wire::Ed25519Signature::from_bytes([96; 64]);
    let bad_evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
        request.unsigned.account_id,
        &bad_operations,
    )
    .unwrap();
    let bad_closure = AccountGovernanceClosureBody::from_evidence(
        request.unsigned.account_id,
        request.unsigned.target_manifest_id,
        request.unsigned.target_heads.clone(),
        request.unsigned.bootstrap_hash,
        &bad_evidence,
    )
    .unwrap();
    let mut bad_unsigned = page.unsigned.clone();
    bad_unsigned.closure_id = derive_account_governance_closure_id(&bad_closure).unwrap();
    bad_unsigned.closure = bad_closure;
    bad_unsigned.envelopes = AccountGovernancePageEnvelopes::new(bad_operations).unwrap();
    let bad_page = fixture
        .approver
        .sign_account_governance_page(bad_unsigned)
        .unwrap();
    assert!(
        verify_account_governance_pages(&opened, &request, std::slice::from_ref(&bad_page))
            .is_err()
    );
    assert!(
        verify_account_governance_pages_for_bootstrap(
            &fixture.bundle,
            envelope.bootstrap_hash,
            &request,
            std::slice::from_ref(&bad_page),
        )
        .is_err()
    );

    let mut transplanted = request.unsigned.clone();
    transplanted.target_manifest_id = hub_core::ids::ManifestId::from_bytes([82; 32]);
    transplanted.requester_manifest_id = transplanted.target_manifest_id;
    let transplanted = fixture
        .initiator
        .sign_account_governance_request(transplanted)
        .unwrap();
    assert!(verify_account_governance_pages(&opened, &transplanted, &[page]).is_err());
}

#[test]
#[ignore = "manual pairing bootstrap vector regeneration"]
fn print_pairing_bootstrap_vectors() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let (envelope, confirmation) = bootstrap_vector_fixture(&fixture, &secret, &exporter);
    let output = format!(
        "bootstrap-hash={}\nbootstrap-encapsulation={}\nbootstrap-ciphertext-hash={}\nbootstrap-envelope-hash={}\nconfirmation-encapsulation={}\nconfirmation-ciphertext={}\nconfirmation-body-hash={}\ncanonical-bundle={}\nbootstrap-ciphertext={}\ncanonical-envelope={}\ncanonical-confirmation={}",
        hex(envelope.bootstrap_hash.as_bytes()),
        hex(envelope.encapsulation.as_bytes()),
        hex(blake3::hash(envelope.ciphertext.as_slice()).as_bytes()),
        hex(blake3::hash(&encode_canonical_body(&envelope).unwrap()).as_bytes()),
        hex(confirmation.encapsulation.as_bytes()),
        hex(confirmation.ciphertext.as_bytes()),
        hex(blake3::hash(&encode_canonical_body(&confirmation).unwrap()).as_bytes()),
        hex(&encode_canonical_body(&fixture.bundle).unwrap()),
        hex(envelope.ciphertext.as_slice()),
        hex(&encode_canonical_body(&envelope).unwrap()),
        hex(&encode_canonical_body(&confirmation).unwrap()),
    );
    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, format!("{output}\n")).unwrap();
    } else {
        println!("{output}");
    }
}

fn bootstrap_vector_fixture(
    fixture: &Fixture,
    secret: &PairingSessionSecret,
    exporter: &PairingExporterSecret,
) -> (PairingBootstrapEnvelope, PairingBootstrapConfirmation) {
    let envelope = seal_pairing_bootstrap(
        secret,
        exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        secret,
        exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    let confirmation = seal_pairing_bootstrap_confirmation(
        secret,
        exporter,
        &fixture.transcript,
        &opened,
        &pairing_activation::pairing_activation(&fixture.initiator, &fixture.bundle, 2),
        &mut PatternEntropy(90),
    )
    .unwrap();
    (envelope, confirmation)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_vectors(input: &str) -> std::collections::BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, value) = line.split_once('=').unwrap();
            let bytes = (0..value.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}

struct Fixture {
    approver: DeviceKeyBundle,
    initiator: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
    bundle: PairingBootstrapBundle,
    governance: Vec<hub_core::governance::GovernanceEnvelope>,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();

        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let initiator = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let approver_endpoint = IrohEndpointId::from_bytes([31; 32]);
        let initiator_endpoint = IrohEndpointId::from_bytes([32; 32]);
        let approver_route = route(&root, &approver);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_manifest = manifest(
            &root,
            1,
            authorize_approver.unsigned.governance_op_id,
            vec![entry(&approver, approver_endpoint)],
        );
        let stale_proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(stale_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorize_approver.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([33; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: initiator_endpoint,
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: approver_endpoint,
                approver_device_id: approver.device_id(),
                approver_device_generation: approver.generation(),
                approver_manifest_id: stale_manifest.manifest_id,
                approver_encryption_public_key: approver.encryption_key().public_key(),
                approver_route: Some(approver_route.clone()),
                approver_nonce: PairingNonce::from_bytes([35; 32]),
                manifest_authority: pairing_manifest_authority(
                    &stale_proof,
                    &approver,
                    offer.session_id,
                ),

                ext: Default::default(),
            },
            offer,
        };
        let authorization = root
            .authorize_pending_device(
                &initiator,
                initiator_endpoint,
                GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let current_manifest = manifest(
            &root,
            2,
            authorization.unsigned.governance_op_id,
            vec![entry(&approver, approver_endpoint)],
        );
        let governance_heads = current_manifest.id_body.governance_heads.clone();
        let governance = vec![authorize_approver.clone(), authorization.clone()];
        let bundle = PairingBootstrapBundle {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization.unsigned.governance_op_id,
            authorization_operation: authorization,
            manifest: hub_core::codec::CanonicalBytes::from_value(&(current_manifest))
                .expect("canonical manifest fixture"),
            source_device_id: approver.device_id(),
            source_device_generation: approver.generation(),
            source_endpoint_id: approver_endpoint,
            source_route: Some(approver_route),
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads,
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            approver,
            initiator,
            transcript,
            bundle,
            governance,
        }
    }
}

fn pairing_manifest_authority(
    proof: &ManifestGovernanceProof,
    approver: &DeviceKeyBundle,
    session_id: PairingSessionId,
) -> ManifestAuthorityCarrier {
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest.decode().unwrap(),
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = approver
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id: approver.device_id(),
            signer_device_generation: approver.generation(),
            commitment,
        })
        .unwrap();
    ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
        ),
    }
}

fn route(root: &RootSigningKey, device: &DeviceKeyBundle) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: 1,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    hub_crypto::verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
}

fn entry(device: &DeviceKeyBundle, iroh_endpoint_id: IrohEndpointId) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id,
    }
}

fn manifest(
    root: &RootSigningKey,

    generation: u32,
    head: GovernanceOpId,
    mut entries: Vec<ActiveDeviceEntry>,
) -> DeviceManifest {
    entries.sort_by_key(|value| value.device_id);
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation,
        governance_heads: GovernanceRefs::new(vec![head]).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
