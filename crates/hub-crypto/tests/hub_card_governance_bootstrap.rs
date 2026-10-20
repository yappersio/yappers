use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageEnvelopes,
        HubCardGovernanceBootstrapPageUnsigned, HubCardGovernanceBootstrapRequest,
        HubCardGovernanceBootstrapRequestUnsigned,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_evidence_set_hash,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceRouteDirectAddresses,
        DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned, DirectAddresses,
        ManifestIdBody, RelayUrls, derive_manifest_id,
    },
    wire::{
        Ed25519Signature, FriendSubmissionSecret, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_device_route_signature, verify_hub_card_governance_bootstrap_anchor_signature,
    verify_hub_card_governance_bootstrap_evidence,
    verify_hub_card_governance_bootstrap_page_signature,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    responder: DeviceKeyBundle,
    other: DeviceKeyBundle,
    manifest: DeviceManifest,
    operation: GovernanceEnvelope,
    card: HubCard,
    request: HubCardGovernanceBootstrapRequest,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([9; 32]);
        let route = route(root.account_id(), &responder, 1);
        let mailbox_inbox_id = MailboxInboxId::from_bytes([10; 32]);
        let operation = root
            .authorize_device(
                &responder,
                endpoint_id,
                mailbox_inbox_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![operation.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: responder.device_id(),
                device_generation: responder.generation(),
                signing_public_key: responder.signing_key().public_key(),
                encryption_public_key: responder.encryption_key().public_key(),
                iroh_endpoint_id: endpoint_id,
            }])
            .unwrap(),
            mailbox_inbox_id,
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        let card = responder
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 3,
                signer_device_id: responder.device_id(),
                signer_device_generation: responder.generation(),
                signer_public_key: responder.signing_key().public_key(),
                iroh_endpoint_id: endpoint_id,
                route: Some(route),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([11; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([12; 16]),
            })
            .unwrap();
        let (request, anchor, pages) = bootstrap(&responder, &manifest, &operation, &card);
        Self {
            responder,
            other,
            manifest,
            operation,
            card,
            request,
            anchor,
            pages,
        }
    }

    fn rebuild_bootstrap(&mut self) {
        (self.request, self.anchor, self.pages) =
            bootstrap(&self.responder, &self.manifest, &self.operation, &self.card);
    }
}

#[test]
fn signed_anchor_page_and_root_verified_evidence_succeed() {
    let fixture = Fixture::new();
    verify_hub_card_governance_bootstrap_anchor_signature(
        fixture.responder.signing_key().public_key(),
        &fixture.anchor,
    )
    .unwrap();
    verify_hub_card_governance_bootstrap_page_signature(
        fixture.responder.signing_key().public_key(),
        &fixture.pages[0],
    )
    .unwrap();

    let evidence = verify_hub_card_governance_bootstrap_evidence(
        &fixture.card,
        &fixture.request,
        &fixture.anchor,
        &fixture.pages,
    )
    .unwrap();
    assert_eq!(evidence.card(), &fixture.card);
    assert_eq!(evidence.request(), &fixture.request);
    assert_eq!(evidence.anchor(), &fixture.anchor);
    assert_eq!(evidence.pages(), fixture.pages);
    assert_eq!(evidence.assembled().envelopes, vec![fixture.operation]);
}

#[test]
fn root_operation_tamper_is_rejected_before_authority_use() {
    let mut fixture = Fixture::new();
    fixture.operation.signature = tampered(fixture.operation.signature);
    fixture.rebuild_bootstrap();
    assert_eq!(
        verify_hub_card_governance_bootstrap_evidence(
            &fixture.card,
            &fixture.request,
            &fixture.anchor,
            &fixture.pages,
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn anchor_and_page_verification_reject_wrong_key_or_signature() {
    let mut fixture = Fixture::new();
    assert_eq!(
        verify_hub_card_governance_bootstrap_anchor_signature(
            fixture.other.signing_key().public_key(),
            &fixture.anchor,
        ),
        Err(CryptoError::InvalidSignature)
    );
    fixture.anchor.responder_signature = tampered(fixture.anchor.responder_signature);
    assert_eq!(
        verify_hub_card_governance_bootstrap_anchor_signature(
            fixture.responder.signing_key().public_key(),
            &fixture.anchor,
        ),
        Err(CryptoError::InvalidSignature)
    );

    assert_eq!(
        verify_hub_card_governance_bootstrap_page_signature(
            fixture.other.signing_key().public_key(),
            &fixture.pages[0],
        ),
        Err(CryptoError::InvalidSignature)
    );
    fixture.pages[0].responder_signature = tampered(fixture.pages[0].responder_signature);
    assert_eq!(
        verify_hub_card_governance_bootstrap_page_signature(
            fixture.responder.signing_key().public_key(),
            &fixture.pages[0],
        ),
        Err(CryptoError::InvalidSignature)
    );

    let fixture = Fixture::new();
    let mut transplanted = fixture.pages[0].clone();
    transplanted.responder_signature = fixture.anchor.responder_signature;
    assert_eq!(
        verify_hub_card_governance_bootstrap_page_signature(
            fixture.responder.signing_key().public_key(),
            &transplanted,
        ),
        Err(CryptoError::InvalidSignature)
    );
}

#[test]
fn signing_rejects_wrong_responder_selector() {
    let fixture = Fixture::new();
    let mut anchor = fixture.anchor.unsigned.clone();
    anchor.responder_device_generation += 1;
    assert_eq!(
        fixture
            .responder
            .sign_hub_card_governance_bootstrap_anchor(anchor),
        Err(CryptoError::SigningIdentityMismatch)
    );

    let mut page = fixture.pages[0].unsigned.clone();
    page.responder_device_generation += 1;
    assert_eq!(
        fixture
            .responder
            .sign_hub_card_governance_bootstrap_page(page),
        Err(CryptoError::SigningIdentityMismatch)
    );
}

#[test]
fn evidence_debug_is_redacted_and_explicitly_non_authoritative() {
    let fixture = Fixture::new();
    let evidence = verify_hub_card_governance_bootstrap_evidence(
        &fixture.card,
        &fixture.request,
        &fixture.anchor,
        &fixture.pages,
    )
    .unwrap();
    let debug = format!("{evidence:?}");
    assert!(debug.contains("GovernanceBootstrapEvidence"));
    assert!(debug.contains("authority_granted: false"));
    assert!(!debug.contains("friend_submission_secret"));
    assert!(!debug.contains("responder_signature"));
}

fn bootstrap(
    responder: &DeviceKeyBundle,
    manifest: &DeviceManifest,
    operation: &GovernanceEnvelope,
    card: &HubCard,
) -> (
    HubCardGovernanceBootstrapRequest,
    HubCardGovernanceBootstrapAnchor,
    Vec<HubCardGovernanceBootstrapPage>,
) {
    let request = request_for(card);
    let envelopes = vec![operation.clone()];
    let request_body = &request.unsigned;
    let anchor = responder
        .sign_hub_card_governance_bootstrap_anchor(HubCardGovernanceBootstrapAnchorUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            candidate_card_hash: request_body.candidate_card_hash,
            account_id: request_body.account_id,
            card_rotation_epoch: request_body.card_rotation_epoch,
            target_manifest_id: request_body.target_manifest_id,
            target_manifest_generation: request_body.target_manifest_generation,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            responder_device_id: request_body.responder_device_id,
            responder_device_generation: request_body.responder_device_generation,
            initiator_endpoint_id: request_body.initiator_endpoint_id,
            responder_endpoint_id: request_body.responder_endpoint_id,
            purpose: request_body.purpose,
            request_nonce: request_body.request_nonce,
            limit: request_body.limit,
            evidence_set_hash: derive_hub_card_governance_bootstrap_evidence_set_hash(
                request_body.account_id,
                &envelopes,
            )
            .unwrap(),
            operation_count: u32::try_from(envelopes.len()).unwrap(),
            aggregate_closure_byte_count:
                derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&envelopes)
                    .unwrap(),
        })
        .unwrap();
    let anchor_body = &anchor.unsigned;
    let page = responder
        .sign_hub_card_governance_bootstrap_page(HubCardGovernanceBootstrapPageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: anchor_body.request_id,
            anchor_id: anchor.anchor_id,
            candidate_card_hash: anchor_body.candidate_card_hash,
            account_id: anchor_body.account_id,
            card_rotation_epoch: anchor_body.card_rotation_epoch,
            target_manifest_id: anchor_body.target_manifest_id,
            target_manifest_generation: anchor_body.target_manifest_generation,
            target_governance_heads: anchor_body.target_governance_heads.clone(),
            responder_device_id: anchor_body.responder_device_id,
            responder_device_generation: anchor_body.responder_device_generation,
            initiator_endpoint_id: anchor_body.initiator_endpoint_id,
            responder_endpoint_id: anchor_body.responder_endpoint_id,
            purpose: anchor_body.purpose,
            request_nonce: anchor_body.request_nonce,
            evidence_set_hash: anchor_body.evidence_set_hash,
            operation_count: anchor_body.operation_count,
            aggregate_closure_byte_count: anchor_body.aggregate_closure_byte_count,
            page_index: 0,
            envelopes: HubCardGovernanceBootstrapPageEnvelopes::new(envelopes).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    (request, anchor, vec![page])
}

fn request_for(card: &HubCard) -> HubCardGovernanceBootstrapRequest {
    let unsigned = HubCardGovernanceBootstrapRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        candidate_card_hash: derive_hub_card_hash(card).unwrap(),
        account_id: card.unsigned.account_id,
        card_rotation_epoch: card.unsigned.rotation_epoch,
        target_manifest_id: card.unsigned.manifest_id,
        target_manifest_generation: card.unsigned.manifest_generation,
        responder_device_id: card.unsigned.signer_device_id,
        responder_device_generation: card.unsigned.signer_device_generation,
        initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        responder_endpoint_id: card.unsigned.iroh_endpoint_id,
        purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
        request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([14; 32]),
        limit: 512,
    };
    HubCardGovernanceBootstrapRequest {
        version: WireVersion::new(),
        request_id: derive_hub_card_governance_bootstrap_request_id(&unsigned).unwrap(),
        unsigned,
    }
}

fn route(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    route_generation: u64,
) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
}

fn tampered(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
