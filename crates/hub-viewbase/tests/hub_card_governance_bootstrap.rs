use std::collections::BTreeSet;

use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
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
    ids::{AccountId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{
        DeviceManifest, DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned,
    },
    wire::{
        Ed25519Signature, FriendSubmissionSecret, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, CryptoError, CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
    DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    verify_hub_card_governance_bootstrap_evidence,
};
use hub_viewbase::{
    HubCardGovernanceBootstrapAuthorityError, ManifestError, ValidatedHubCardGovernanceBootstrap,
    reduce_governance, validate_hub_card_governance_bootstrap,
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
    root: RootSigningKey,
    responder: DeviceKeyBundle,
    other: DeviceKeyBundle,
    mailbox_inbox_id: MailboxInboxId,
    operations: Vec<RootGovernanceEnvelope>,
    manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let mailbox_inbox_id = MailboxInboxId::from_bytes([10; 32]);
        let first = root
            .authorize_device(
                &responder,
                binding(root.account_id(), &responder, 9, 1),
                mailbox_inbox_id,
                refs([]),
                0,
            )
            .unwrap();
        let second = root
            .authorize_device(
                &other,
                binding(root.account_id(), &other, 19, 1),
                mailbox_inbox_id,
                refs([first.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let operations = vec![first, second];
        let manifest = reduce_governance(root.account_id(), &operations)
            .unwrap()
            .manifest
            .unwrap();
        Self {
            root,
            responder,
            other,
            mailbox_inbox_id,
            operations,
            manifest,
        }
    }

    fn card(&self) -> HubCard {
        self.card_for(
            &self.responder,
            binding(self.root.account_id(), &self.responder, 9, 1),
            self.manifest.manifest_id,
            self.manifest.id_body.generation,
            self.mailbox_inbox_id,
        )
    }

    fn card_for(
        &self,
        signer: &DeviceKeyBundle,
        transport_binding: TransportBinding,
        manifest_id: ManifestId,
        manifest_generation: u32,
        mailbox_inbox_id: MailboxInboxId,
    ) -> HubCard {
        signer
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 3,
                signer_device_id: signer.device_id(),
                signer_device_generation: signer.generation(),
                signer_public_key: signer.signing_key().public_key(),
                transport_binding,
                manifest_id,
                manifest_generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([11; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([12; 16]),
            })
            .unwrap()
    }

    fn evidence(
        &self,
        card: HubCard,
        signer: &DeviceKeyBundle,
        operations: &[RootGovernanceEnvelope],
        page_size: usize,
    ) -> CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
        let (request, anchor, pages) = bootstrap(signer, &card, operations, page_size);
        verify_hub_card_governance_bootstrap_evidence(&card, &request, &anchor, &pages).unwrap()
    }

    fn authority(&self) -> ValidatedHubCardGovernanceBootstrap {
        validate_hub_card_governance_bootstrap(self.evidence(
            self.card(),
            &self.responder,
            &self.operations,
            self.operations.len(),
        ))
        .unwrap()
    }
}

#[test]
fn valid_proofless_root_closure_yields_exact_manifest_and_card_authority() {
    let fixture = Fixture::new();
    let card = fixture.card();
    let authority = validate_hub_card_governance_bootstrap(fixture.evidence(
        card.clone(),
        &fixture.responder,
        &fixture.operations,
        fixture.operations.len(),
    ))
    .unwrap();

    assert_eq!(authority.card(), &card);
    assert_eq!(authority.verified_card().card(), &card);
    assert_eq!(authority.manifest(), &fixture.manifest);
    assert_eq!(authority.reduction().manifest, Ok(fixture.manifest));
    let mut expected_envelopes = fixture.operations;
    expected_envelopes.sort_by_key(|operation| operation.unsigned.governance_op_id);
    assert_eq!(authority.governance_envelopes(), expected_envelopes);
    assert_eq!(
        authority.root_verified_evidence().assembled().envelopes,
        expected_envelopes
    );
}

#[test]
fn invalid_anchor_page_or_card_signature_never_yields_authority() {
    let fixture = Fixture::new();

    let card = fixture.card();
    let (request, mut anchor, pages) = bootstrap(&fixture.responder, &card, &fixture.operations, 2);
    anchor.responder_signature = tampered(anchor.responder_signature);
    let evidence =
        verify_hub_card_governance_bootstrap_evidence(&card, &request, &anchor, &pages).unwrap();
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::InvalidAnchorSignature
    );

    let (request, anchor, mut pages) = bootstrap(&fixture.responder, &card, &fixture.operations, 2);
    pages[0].responder_signature = tampered(pages[0].responder_signature);
    let evidence =
        verify_hub_card_governance_bootstrap_evidence(&card, &request, &anchor, &pages).unwrap();
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::InvalidPageSignature
    );

    let mut card = fixture.card();
    card.device_signature = tampered(card.device_signature);
    let evidence = fixture.evidence(card, &fixture.responder, &fixture.operations, 2);
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::InvalidHubCard
    );
}

#[test]
fn candidate_manifest_and_responder_selector_mismatches_fail_closed() {
    let fixture = Fixture::new();
    for card in [
        fixture.card_for(
            &fixture.responder,
            binding(fixture.root.account_id(), &fixture.responder, 9, 1),
            ManifestId::from_bytes([81; 32]),
            fixture.manifest.id_body.generation,
            fixture.mailbox_inbox_id,
        ),
        fixture.card_for(
            &fixture.responder,
            binding(fixture.root.account_id(), &fixture.responder, 9, 1),
            fixture.manifest.manifest_id,
            fixture.manifest.id_body.generation + 1,
            fixture.mailbox_inbox_id,
        ),
        fixture.card_for(
            &fixture.responder,
            binding(fixture.root.account_id(), &fixture.responder, 9, 1),
            fixture.manifest.manifest_id,
            fixture.manifest.id_body.generation,
            MailboxInboxId::from_bytes([82; 32]),
        ),
    ] {
        let evidence = fixture.evidence(card, &fixture.responder, &fixture.operations, 2);
        assert_eq!(
            validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
            HubCardGovernanceBootstrapAuthorityError::ManifestSelectorMismatch
        );
    }

    let mut wrong_key = fixture.card();
    wrong_key.unsigned.signer_public_key = fixture.other.signing_key().public_key();
    let evidence = fixture.evidence(wrong_key, &fixture.responder, &fixture.operations, 2);
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::ResponderSelectorMismatch
    );

    let outsider = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let wrong_device = fixture.card_for(
        &outsider,
        binding(fixture.root.account_id(), &outsider, 59, 1),
        fixture.manifest.manifest_id,
        fixture.manifest.id_body.generation,
        fixture.mailbox_inbox_id,
    );
    let evidence = fixture.evidence(wrong_device, &outsider, &fixture.operations, 2);
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::ResponderSelectorMismatch
    );

    let endpoint_conflict = fixture.card_for(
        &fixture.responder,
        binding(fixture.root.account_id(), &fixture.responder, 99, 1),
        fixture.manifest.manifest_id,
        fixture.manifest.id_body.generation,
        fixture.mailbox_inbox_id,
    );
    let evidence = fixture.evidence(
        endpoint_conflict,
        &fixture.responder,
        &fixture.operations,
        2,
    );
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::ResponderEndpointMismatch
    );
}

#[test]
fn semantic_rejected_conflicting_and_incomplete_closures_fail_closed() {
    let fixture = Fixture::new();
    let first = fixture.operations[0].clone();
    let rejected = fixture
        .root
        .authorize_device(
            &fixture.other,
            binding(fixture.root.account_id(), &fixture.other, 29, 1),
            fixture.mailbox_inbox_id,
            refs([first.unsigned.governance_op_id]),
            2,
        )
        .unwrap();
    let rejected_operations = vec![first.clone(), rejected];
    let evidence = fixture.evidence(fixture.card(), &fixture.responder, &rejected_operations, 2);
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::RejectedGovernance
    );

    let conflicting = fixture
        .root
        .authorize_device(
            &fixture.responder,
            binding(fixture.root.account_id(), &fixture.responder, 39, 1),
            fixture.mailbox_inbox_id,
            refs([]),
            0,
        )
        .unwrap();
    let conflicting_operations = vec![first, conflicting];
    let evidence = fixture.evidence(
        fixture.card(),
        &fixture.responder,
        &conflicting_operations,
        2,
    );
    assert_eq!(
        validate_hub_card_governance_bootstrap(evidence).unwrap_err(),
        HubCardGovernanceBootstrapAuthorityError::Manifest(ManifestError::ConflictingAuthorization)
    );

    let missing_parent = GovernanceOpId::from_bytes([99; 32]);
    let orphan = fixture
        .root
        .authorize_device(
            &fixture.responder,
            binding(fixture.root.account_id(), &fixture.responder, 49, 1),
            fixture.mailbox_inbox_id,
            refs([missing_parent]),
            1,
        )
        .unwrap();
    let card = fixture.card();
    let (request, anchor, pages) = bootstrap(&fixture.responder, &card, &[orphan], 1);
    assert_eq!(
        verify_hub_card_governance_bootstrap_evidence(&card, &request, &anchor, &pages)
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn canonical_source_permutation_and_page_partition_yield_same_authority() {
    let fixture = Fixture::new();
    let card = fixture.card();
    let forward = fixture.evidence(card.clone(), &fixture.responder, &fixture.operations, 2);
    let mut reversed = fixture.operations.clone();
    reversed.reverse();
    let partitioned = fixture.evidence(card, &fixture.responder, &reversed, 1);

    let forward = validate_hub_card_governance_bootstrap(forward).unwrap();
    let partitioned = validate_hub_card_governance_bootstrap(partitioned).unwrap();
    assert_eq!(forward.card(), partitioned.card());
    assert_eq!(forward.manifest(), partitioned.manifest());
    assert_eq!(forward.reduction(), partitioned.reduction());
    assert_eq!(
        forward.governance_envelopes(),
        partitioned.governance_envelopes()
    );
}

#[test]
fn authority_debug_is_bounded_and_redacted() {
    let authority = Fixture::new().authority();
    let debug = format!("{authority:?}");
    assert!(debug.contains("ValidatedHubCardGovernanceBootstrap"));
    assert!(debug.contains("operation_count: 2"));
    assert!(debug.len() < 512);
    for forbidden in [
        "friend_submission_secret",
        "device_signature",
        "root_signature",
        "responder_signature",
        "envelopes",
    ] {
        assert!(!debug.contains(forbidden));
    }
}

fn bootstrap(
    responder: &DeviceKeyBundle,
    card: &HubCard,
    operations: &[RootGovernanceEnvelope],
    page_size: usize,
) -> (
    HubCardGovernanceBootstrapRequest,
    HubCardGovernanceBootstrapAnchor,
    Vec<HubCardGovernanceBootstrapPage>,
) {
    let mut envelopes = operations.to_vec();
    envelopes.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let request = request_for(card, page_size);
    let request_body = &request.unsigned;
    let anchor = responder
        .sign_hub_card_governance_bootstrap_anchor(HubCardGovernanceBootstrapAnchorUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            candidate_card_hash: request_body.candidate_card_hash,
            account_id: request_body.account_id,
            card_rotation_epoch: request_body.card_rotation_epoch,
            target_manifest_id: request_body.target_manifest_id,
            target_manifest_generation: request_body.target_manifest_generation,
            target_governance_heads: structural_heads(&envelopes),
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
    let page_count = envelopes.len().div_ceil(page_size);
    let pages = envelopes
        .chunks(page_size)
        .enumerate()
        .map(|(index, chunk)| {
            let anchor_body = &anchor.unsigned;
            let complete = index + 1 == page_count;
            responder
                .sign_hub_card_governance_bootstrap_page(HubCardGovernanceBootstrapPageUnsigned {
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
                    page_index: u32::try_from(index).unwrap(),
                    envelopes: HubCardGovernanceBootstrapPageEnvelopes::new(chunk.to_vec())
                        .unwrap(),
                    next_cursor: (!complete)
                        .then_some(chunk.last().unwrap().unsigned.governance_op_id),
                    complete,
                })
                .unwrap()
        })
        .collect();
    (request, anchor, pages)
}

fn request_for(card: &HubCard, page_size: usize) -> HubCardGovernanceBootstrapRequest {
    let unsigned = HubCardGovernanceBootstrapRequestUnsigned {
        version: WireVersion::new(),
        candidate_card_hash: derive_hub_card_hash(card).unwrap(),
        account_id: card.unsigned.account_id,
        card_rotation_epoch: card.unsigned.rotation_epoch,
        target_manifest_id: card.unsigned.manifest_id,
        target_manifest_generation: card.unsigned.manifest_generation,
        responder_device_id: card.unsigned.signer_device_id,
        responder_device_generation: card.unsigned.signer_device_generation,
        initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        responder_endpoint_id: card.unsigned.transport_binding.unsigned.iroh_endpoint_id,
        purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
        request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([14; 32]),
        limit: u16::try_from(page_size).unwrap(),
    };
    HubCardGovernanceBootstrapRequest {
        version: WireVersion::new(),
        request_id: derive_hub_card_governance_bootstrap_request_id(&unsigned).unwrap(),
        unsigned,
    }
}

fn structural_heads(operations: &[RootGovernanceEnvelope]) -> GovernanceRefs {
    let mut heads = operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    for operation in operations {
        for parent in operation.unsigned.id_body.parents.as_slice() {
            heads.remove(parent);
        }
    }
    GovernanceRefs::new(heads.into_iter().collect()).unwrap()
}

fn binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_byte: u8,
    addressing_generation: u32,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_byte; 32]),
            addressing_generation,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into_iter().collect()).unwrap()
}

fn tampered(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
