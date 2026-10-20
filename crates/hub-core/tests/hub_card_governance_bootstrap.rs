#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageEnvelopes,
        HubCardGovernanceBootstrapPageUnsigned, HubCardGovernanceBootstrapPath,
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
        HubCardGovernanceBootstrapShapeError,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS, assemble_hub_card_governance_bootstrap_pages,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_anchor_id,
        derive_hub_card_governance_bootstrap_envelope_digest,
        derive_hub_card_governance_bootstrap_evidence_set_hash,
        derive_hub_card_governance_bootstrap_page_id,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
        hub_card_governance_bootstrap_path,
    },
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId},
    limits::{INLINE_HUB_CARD_BYTES, MANIFEST_PROOF_BYTES},
    manifest::{
        DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned, DirectAddresses,
        ManifestProofBytes, RelayUrls,
    },
    manifest_refresh::{
        ManifestRefreshBody, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_route_hash,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
        HubCardGovernanceBootstrapPurpose, HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};

struct Fixture {
    card: HubCard,
    request: HubCardGovernanceBootstrapRequest,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
    envelopes: Vec<GovernanceEnvelope>,
    root_operation_id: GovernanceOpId,
}

fn route_card() -> HubCard {
    let account_id = AccountId::from_bytes([1; 32]);
    let device_id = DeviceId::from_bytes([2; 32]);
    let endpoint_id = IrohEndpointId::from_bytes([3; 32]);
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 7,
            signer_device_id: device_id,
            signer_device_generation: 4,
            signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            iroh_endpoint_id: endpoint_id,
            route: Some(DeviceRouteEnvelope {
                version: WireVersion::new(),
                unsigned: DeviceRouteUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id,
                    device_id,
                    device_generation: 4,
                    route_generation: 2,
                    issued_at_ms: 1,
                    expires_at_ms: 2,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                },
                device_signature: Ed25519Signature::from_bytes([5; 64]),
            }),
            manifest_id: ManifestId::from_bytes([6; 32]),
            manifest_generation: 8,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([8; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([9; 16]),
        },
        device_signature: Ed25519Signature::from_bytes([10; 64]),
    }
}

fn governance_chain(
    account_id: AccountId,
    count: usize,
) -> (Vec<GovernanceEnvelope>, GovernanceOpId, GovernanceOpId) {
    let mut envelopes = Vec::with_capacity(count);
    let mut parent = None;
    let mut root = None;
    for index in 0..count {
        let marker = u8::try_from(index % 251 + 1).unwrap();
        let payload = DeviceRevokedWithLanesPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            device_id: DeviceId::from_bytes([marker; 32]),
            device_generation: u32::try_from(index + 1).unwrap(),
            frozen_seq: 0,
            frozen_head: None,
            relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            room_lane_map_root: None,
        };
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            parents: GovernanceRefs::new(parent.into_iter().collect()).unwrap(),
            logical_height: u64::try_from(index).unwrap(),
            action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let operation_id = derive_governance_op_id(&id_body).unwrap();
        root.get_or_insert(operation_id);
        envelopes.push(GovernanceEnvelope {
            signer: hub_core::governance::GovernanceSigner::Root,
            unsigned: GovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id: operation_id,
                id_body,
            },
            signature: Ed25519Signature::from_bytes([marker; 64]),
        });
        parent = Some(operation_id);
    }
    let head = parent.unwrap();
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    (envelopes, root.unwrap(), head)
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
        initiator_endpoint_id: IrohEndpointId::from_bytes([11; 32]),
        responder_endpoint_id: card.unsigned.iroh_endpoint_id,
        purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
        request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([12; 32]),
        limit: 512,
    };
    HubCardGovernanceBootstrapRequest {
        version: WireVersion::new(),
        request_id: derive_hub_card_governance_bootstrap_request_id(&unsigned).unwrap(),
        unsigned,
    }
}

fn anchor_for(
    request: &HubCardGovernanceBootstrapRequest,
    heads: GovernanceRefs,
    envelopes: &[GovernanceEnvelope],
) -> HubCardGovernanceBootstrapAnchor {
    let request_body = &request.unsigned;
    let unsigned = HubCardGovernanceBootstrapAnchorUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request.request_id,
        candidate_card_hash: request_body.candidate_card_hash,
        account_id: request_body.account_id,
        card_rotation_epoch: request_body.card_rotation_epoch,
        target_manifest_id: request_body.target_manifest_id,
        target_manifest_generation: request_body.target_manifest_generation,
        target_governance_heads: heads,
        responder_device_id: request_body.responder_device_id,
        responder_device_generation: request_body.responder_device_generation,
        initiator_endpoint_id: request_body.initiator_endpoint_id,
        responder_endpoint_id: request_body.responder_endpoint_id,
        purpose: request_body.purpose,
        request_nonce: request_body.request_nonce,
        limit: request_body.limit,
        evidence_set_hash: derive_hub_card_governance_bootstrap_evidence_set_hash(
            request_body.account_id,
            envelopes,
        )
        .unwrap(),
        operation_count: u32::try_from(envelopes.len()).unwrap(),
        aggregate_closure_byte_count:
            derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(envelopes).unwrap(),
    };
    HubCardGovernanceBootstrapAnchor {
        version: WireVersion::new(),
        anchor_id: derive_hub_card_governance_bootstrap_anchor_id(&unsigned).unwrap(),
        unsigned,
        responder_signature: Ed25519Signature::from_bytes([13; 64]),
    }
}

fn pages_for(
    anchor: &HubCardGovernanceBootstrapAnchor,
    envelopes: &[GovernanceEnvelope],
) -> Vec<HubCardGovernanceBootstrapPage> {
    pages_for_chunk_size(anchor, envelopes, usize::from(anchor.unsigned.limit))
}

fn pages_for_chunk_size(
    anchor: &HubCardGovernanceBootstrapAnchor,
    envelopes: &[GovernanceEnvelope],
    chunk_size: usize,
) -> Vec<HubCardGovernanceBootstrapPage> {
    assert!((1..=usize::from(anchor.unsigned.limit)).contains(&chunk_size));
    let page_count = envelopes.len().div_ceil(chunk_size);
    envelopes
        .chunks(chunk_size)
        .enumerate()
        .map(|(index, chunk)| {
            let complete = index + 1 == page_count;
            let unsigned = HubCardGovernanceBootstrapPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: anchor.unsigned.request_id,
                anchor_id: anchor.anchor_id,
                candidate_card_hash: anchor.unsigned.candidate_card_hash,
                account_id: anchor.unsigned.account_id,
                card_rotation_epoch: anchor.unsigned.card_rotation_epoch,
                target_manifest_id: anchor.unsigned.target_manifest_id,
                target_manifest_generation: anchor.unsigned.target_manifest_generation,
                target_governance_heads: anchor.unsigned.target_governance_heads.clone(),
                responder_device_id: anchor.unsigned.responder_device_id,
                responder_device_generation: anchor.unsigned.responder_device_generation,
                initiator_endpoint_id: anchor.unsigned.initiator_endpoint_id,
                responder_endpoint_id: anchor.unsigned.responder_endpoint_id,
                purpose: anchor.unsigned.purpose,
                request_nonce: anchor.unsigned.request_nonce,
                evidence_set_hash: anchor.unsigned.evidence_set_hash,
                operation_count: anchor.unsigned.operation_count,
                aggregate_closure_byte_count: anchor.unsigned.aggregate_closure_byte_count,
                page_index: u32::try_from(index).unwrap(),
                envelopes: HubCardGovernanceBootstrapPageEnvelopes::new(chunk.to_vec()).unwrap(),
                next_cursor: (!complete).then(|| chunk.last().unwrap().unsigned.governance_op_id),
                complete,
            };
            HubCardGovernanceBootstrapPage {
                version: WireVersion::new(),
                page_id: derive_hub_card_governance_bootstrap_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([14 + index as u8; 64]),
            }
        })
        .collect()
}

fn fixture(operation_count: usize) -> Fixture {
    let card = route_card();
    let request = request_for(&card);
    let (envelopes, root_operation_id, head) =
        governance_chain(card.unsigned.account_id, operation_count);
    let anchor = anchor_for(
        &request,
        GovernanceRefs::new(vec![head]).unwrap(),
        &envelopes,
    );
    let pages = pages_for(&anchor, &envelopes);
    Fixture {
        card,
        request,
        anchor,
        pages,
        envelopes,
        root_operation_id,
    }
}

fn rederive_anchor(anchor: &mut HubCardGovernanceBootstrapAnchor) {
    anchor.anchor_id = derive_hub_card_governance_bootstrap_anchor_id(&anchor.unsigned).unwrap();
}

fn assert_request_tamper_rejected(
    fixture: &Fixture,
    mutate: impl FnOnce(&mut HubCardGovernanceBootstrapRequestUnsigned),
) {
    let mut request = fixture.request.clone();
    mutate(&mut request.unsigned);
    request.request_id =
        derive_hub_card_governance_bootstrap_request_id(&request.unsigned).unwrap();
    assert_eq!(
        fixture.anchor.validate_for_request(&request),
        Err(HubCardGovernanceBootstrapShapeError::BindingMismatch)
    );
}

#[test]
fn underfilled_public_pages_are_bounded_by_claimed_operation_count() {
    let mut fixture = fixture(4);
    assert_eq!(fixture.request.unsigned.limit, 512);
    fixture.pages = pages_for_chunk_size(&fixture.anchor, &fixture.envelopes, 2);
    assert_eq!(fixture.pages.len(), 2);
    assert!(
        fixture
            .pages
            .iter()
            .all(|page| page.unsigned.envelopes.len() < 512)
    );

    let assembled = assemble_hub_card_governance_bootstrap_pages(
        &fixture.card,
        &fixture.request,
        &fixture.anchor,
        &fixture.pages,
    )
    .unwrap();
    assert_eq!(assembled.envelopes, fixture.envelopes);
}

#[test]
fn page_count_above_claimed_operation_count_fails_closed() {
    let fixture = fixture(2);
    let excess_pages = vec![fixture.pages[0].clone(); 3];
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &fixture.card,
            &fixture.request,
            &fixture.anchor,
            &excess_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPagination)
    );
}

#[test]
fn inline_policy_and_public_shape_bounds_are_exact() {
    let inline_proof = ManifestProofBytes::new(vec![1]).unwrap();
    assert_eq!(
        hub_card_governance_bootstrap_path(1, None, 1_024),
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(512, None, 1_024),
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(512, Some(&inline_proof), INLINE_HUB_CARD_BYTES,),
        Ok(HubCardGovernanceBootstrapPath::Inline)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(512, Some(&inline_proof), INLINE_HUB_CARD_BYTES + 1,),
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(513, Some(&inline_proof), 1_024),
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(100_000, None, 1_024),
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    );
    assert_eq!(
        hub_card_governance_bootstrap_path(100_001, None, 1_024),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPolicy)
    );
    assert!(ManifestProofBytes::new(vec![0; MANIFEST_PROOF_BYTES]).is_ok());
    assert!(ManifestProofBytes::new(vec![0; MANIFEST_PROOF_BYTES + 1]).is_err());

    for operation_count in [1, 512] {
        let proofless = fixture(operation_count);
        assert!(
            assemble_hub_card_governance_bootstrap_pages(
                &proofless.card,
                &proofless.request,
                &proofless.anchor,
                &proofless.pages,
            )
            .is_ok()
        );
    }

    let fixture = fixture(513);
    assert!(fixture.anchor.validate_shape().is_ok());
    let mut maximum = fixture.anchor.unsigned.clone();
    maximum.operation_count = MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS as u32;
    assert!(maximum.validate_shape().is_ok());
    maximum.operation_count += 1;
    assert_eq!(
        maximum.validate_shape(),
        Err(HubCardGovernanceBootstrapShapeError::InvalidAnchor)
    );
    maximum.operation_count = 513;
    maximum.aggregate_closure_byte_count =
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES as u32;
    assert!(maximum.validate_shape().is_ok());
    maximum.aggregate_closure_byte_count += 1;
    assert_eq!(
        maximum.validate_shape(),
        Err(HubCardGovernanceBootstrapShapeError::InvalidAnchor)
    );
    assert!(
        HubCardGovernanceBootstrapPageEnvelopes::new(vec![fixture.envelopes[0].clone(); 513])
            .is_err()
    );
}

#[test]
fn public_pages_assemble_and_carriers_round_trip() {
    let fixture = fixture(513);
    encode_canonical_body(&fixture.request).unwrap();
    encode_canonical_body(&fixture.anchor).unwrap();
    encode_canonical_body(&fixture.pages[0]).unwrap();
    assert_eq!(
        derive_hub_card_hash(&fixture.card).unwrap().as_bytes(),
        &[
            0xb6, 0xea, 0xd6, 0x67, 0x07, 0x75, 0x54, 0x00, 0x32, 0xfe, 0xb5, 0x9d, 0xd6, 0xaa,
            0x50, 0x5e, 0x0a, 0xf9, 0xbb, 0xf4, 0x33, 0xbf, 0xf6, 0xb0, 0xa0, 0xc4, 0x43, 0x71,
            0x1b, 0x8e, 0x63, 0xd1,
        ]
    );
    assert_eq!(
        fixture.request.request_id.as_bytes(),
        &[
            0xba, 0x4b, 0x0c, 0xf6, 0xc5, 0x7d, 0xf7, 0x91, 0xb5, 0x64, 0x84, 0xf4, 0xb2, 0x15,
            0x67, 0x62, 0xe9, 0x82, 0xd3, 0xa4, 0xe1, 0xe0, 0x8f, 0x98, 0x30, 0xc3, 0x36, 0x75,
            0xa5, 0xea, 0x60, 0x05,
        ]
    );
    assert_eq!(
        fixture.anchor.anchor_id.as_bytes(),
        &[
            0xcb, 0x17, 0xea, 0x8c, 0x05, 0x8f, 0x04, 0x66, 0x00, 0xa5, 0x34, 0xfc, 0xac, 0x6b,
            0x66, 0x72, 0xf4, 0x8c, 0x8b, 0x0c, 0xff, 0x90, 0xaf, 0x5b, 0x57, 0xb9, 0x62, 0x03,
            0xe1, 0x55, 0x3a, 0xa0,
        ]
    );
    assert_eq!(
        fixture.pages[0].page_id.as_bytes(),
        &[
            0xf5, 0xb2, 0x57, 0x5d, 0xb7, 0x23, 0x94, 0x30, 0x47, 0xcf, 0x74, 0x38, 0xdc, 0x4c,
            0x12, 0x6e, 0xe9, 0xcd, 0x9e, 0x64, 0x8b, 0xa4, 0xfe, 0xa1, 0x6e, 0xf7, 0xa1, 0x87,
            0x9b, 0x75, 0x4d, 0x81,
        ]
    );
    assert_eq!(
        fixture.anchor.unsigned.evidence_set_hash.as_bytes(),
        &[
            0x46, 0xc1, 0xf0, 0xf6, 0x8b, 0xa5, 0xd6, 0x2c, 0x77, 0x2d, 0xf0, 0xc3, 0x0d, 0x2f,
            0x99, 0xd4, 0xf1, 0x9d, 0xa1, 0xe7, 0xd8, 0xf9, 0x93, 0x84, 0xca, 0x9f, 0x9c, 0x86,
            0x01, 0xde, 0xce, 0x86,
        ]
    );
    assert_ne!(
        derive_hub_card_hash(&fixture.card).unwrap().as_bytes(),
        derive_manifest_refresh_route_hash(&fixture.card)
            .unwrap()
            .as_bytes()
    );
    assert_ne!(
        derive_hub_card_governance_bootstrap_envelope_digest(&fixture.envelopes[0])
            .unwrap()
            .as_bytes(),
        derive_manifest_refresh_envelope_digest(&fixture.envelopes[0])
            .unwrap()
            .as_bytes()
    );
    let assembled = assemble_hub_card_governance_bootstrap_pages(
        &fixture.card,
        &fixture.request,
        &fixture.anchor,
        &fixture.pages,
    )
    .unwrap();
    assert_eq!(assembled.envelopes, fixture.envelopes);
    assert_eq!(assembled.anchor, fixture.anchor);

    let request_body =
        ManifestRefreshBody::from_hub_card_governance_bootstrap_request(&fixture.request).unwrap();
    let request_body = decode_canonical_body::<ManifestRefreshBody>(
        &encode_canonical_body(&request_body).unwrap(),
    )
    .unwrap();
    assert_eq!(
        request_body
            .decode_hub_card_governance_bootstrap_request()
            .unwrap(),
        fixture.request
    );

    let anchor_body =
        ManifestRefreshBody::from_hub_card_governance_bootstrap_anchor(&fixture.anchor).unwrap();
    assert_eq!(
        anchor_body
            .decode_hub_card_governance_bootstrap_anchor()
            .unwrap(),
        fixture.anchor
    );
    let page_body =
        ManifestRefreshBody::from_hub_card_governance_bootstrap_page(&fixture.pages[0]).unwrap();
    assert_eq!(
        page_body
            .decode_hub_card_governance_bootstrap_page()
            .unwrap(),
        fixture.pages[0]
    );
}

#[test]
#[ignore]
fn emit_public_page_bootstrap_vectors() {
    let fixture = fixture(513);
    let vectors = [
        (
            "HUB_CARD_HASH",
            data_encoding::HEXLOWER.encode(derive_hub_card_hash(&fixture.card).unwrap().as_bytes()),
        ),
        (
            "REQUEST_ID",
            data_encoding::HEXLOWER.encode(fixture.request.request_id.as_bytes()),
        ),
        (
            "ANCHOR_ID",
            data_encoding::HEXLOWER.encode(fixture.anchor.anchor_id.as_bytes()),
        ),
        (
            "FIRST_PAGE_ID",
            data_encoding::HEXLOWER.encode(fixture.pages[0].page_id.as_bytes()),
        ),
        (
            "EVIDENCE_SET_HASH",
            data_encoding::HEXLOWER.encode(fixture.anchor.unsigned.evidence_set_hash.as_bytes()),
        ),
    ];
    let output = vectors
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\n");

    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, format!("{output}\n")).unwrap();
    } else {
        println!("{output}");
    }
}

#[test]
fn card_hash_selector_endpoint_and_nonce_tamper_fail_closed() {
    let fixture = fixture(513);
    let mut card = fixture.card.clone();
    card.unsigned.rotation_epoch += 1;
    assert_eq!(
        fixture.request.validate_for_card(&card),
        Err(HubCardGovernanceBootstrapShapeError::InvalidCard)
    );

    assert_request_tamper_rejected(&fixture, |request| {
        request.candidate_card_hash = hub_core::ids::HubCardHash::from_bytes([21; 32]);
    });
    assert_request_tamper_rejected(&fixture, |request| {
        request.responder_device_id = DeviceId::from_bytes([22; 32]);
    });
    assert_request_tamper_rejected(&fixture, |request| {
        request.responder_endpoint_id = IrohEndpointId::from_bytes([23; 32]);
    });
    assert_request_tamper_rejected(&fixture, |request| {
        request.request_nonce = HubCardGovernanceBootstrapRequestNonce::from_bytes([24; 32]);
    });
}

#[test]
fn order_duplicate_and_missing_ancestor_fail_closed() {
    let base = fixture(513);
    let mut reordered = base.pages.clone();
    reordered.swap(0, 1);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &base.anchor,
            &reordered,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPagination)
    );

    let mut excess_pages = base.pages.clone();
    excess_pages.push(base.pages[1].clone());
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &base.anchor,
            &excess_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPagination)
    );

    let mut cursor = base.pages.clone();
    cursor[0].unsigned.next_cursor = Some(GovernanceOpId::from_bytes([26; 32]));
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &base.anchor,
            &cursor,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPage)
    );

    let mut duplicate = base.pages.clone();
    let mut duplicate_envelopes = duplicate[0].unsigned.envelopes.clone().into_inner();
    duplicate_envelopes[1] = duplicate_envelopes[0].clone();
    duplicate[0].unsigned.envelopes =
        HubCardGovernanceBootstrapPageEnvelopes::new(duplicate_envelopes).unwrap();
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &base.anchor,
            &duplicate,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidPage)
    );

    let mut missing = fixture(514);
    missing
        .envelopes
        .retain(|envelope| envelope.unsigned.governance_op_id != missing.root_operation_id);
    missing.anchor = anchor_for(
        &missing.request,
        missing.anchor.unsigned.target_governance_heads.clone(),
        &missing.envelopes,
    );
    missing.pages = pages_for(&missing.anchor, &missing.envelopes);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &missing.card,
            &missing.request,
            &missing.anchor,
            &missing.pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    );
}

#[test]
fn count_byte_count_and_commitment_tamper_fail_closed() {
    let base = fixture(513);

    let count_overflow = fixture(514);
    let mut claimed_count = count_overflow.anchor.clone();
    claimed_count.unsigned.operation_count = 513;
    rederive_anchor(&mut claimed_count);
    let claimed_count_pages = pages_for(&claimed_count, &count_overflow.envelopes);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &count_overflow.card,
            &count_overflow.request,
            &claimed_count,
            &claimed_count_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    );

    let mut count = base.anchor.clone();
    count.unsigned.operation_count += 1;
    rederive_anchor(&mut count);
    let count_pages = pages_for(&count, &base.envelopes);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &count,
            &count_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    );

    let mut bytes = base.anchor.clone();
    bytes.unsigned.aggregate_closure_byte_count -= 1;
    rederive_anchor(&mut bytes);
    let byte_pages = pages_for(&bytes, &base.envelopes);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &bytes,
            &byte_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    );

    let mut commitment = base.anchor.clone();
    commitment.unsigned.evidence_set_hash =
        hub_core::ids::HubCardGovernanceBootstrapEvidenceSetHash::from_bytes([25; 32]);
    rederive_anchor(&mut commitment);
    let commitment_pages = pages_for(&commitment, &base.envelopes);
    assert_eq!(
        assemble_hub_card_governance_bootstrap_pages(
            &base.card,
            &base.request,
            &commitment,
            &commitment_pages,
        ),
        Err(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    );
}
