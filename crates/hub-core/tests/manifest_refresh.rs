#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::decode_canonical_body,
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        RelayUrls,
    },
    manifest_refresh::{
        ManifestRefreshBody, ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPage, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, ManifestRefreshRequestUnsigned,
        ManifestRefreshShapeError, assemble_manifest_refresh_pages,
        derive_manifest_refresh_closure_id, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_page_id,
        derive_manifest_refresh_request_id, derive_manifest_refresh_route_hash,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, ManifestRefreshRequestNonce,
        WireVersion,
    },
};

fn governance_envelope(account: AccountId, marker: u8) -> GovernanceEnvelope {
    let payload = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: hub_core::bounded::BoundedBytes::new(
            encode_canonical_body(&payload).unwrap(),
        )
        .unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([marker + 40; 64]),
    }
}

fn route_card(
    account: AccountId,
    device_id: DeviceId,
    endpoint_id: IrohEndpointId,
    manifest_id: ManifestId,
) -> HubCard {
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 0,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([32; 32]),
            iroh_endpoint_id: endpoint_id,
            route: Some(DeviceRouteEnvelope {
                version: WireVersion::new(),
                unsigned: DeviceRouteUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: account,
                    device_id,
                    device_generation: 1,
                    route_generation: 1,
                    issued_at_ms: 1,
                    expires_at_ms: 2,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                },
                device_signature: Ed25519Signature::from_bytes([31; 64]),
            }),
            manifest_id,
            manifest_generation: 2,
            inline_manifest_proof: None,
        },
        device_signature: Ed25519Signature::from_bytes([36; 64]),
    }
}

fn fixture() -> (ManifestRefreshRequest, Vec<ManifestRefreshPage>) {
    let requester_account = AccountId::from_bytes([1; 32]);
    let responder_account = AccountId::from_bytes([2; 32]);
    let requester_device_id = DeviceId::from_bytes([3; 32]);
    let responder_device_id = DeviceId::from_bytes([4; 32]);
    let initiator_endpoint_id = IrohEndpointId::from_bytes([10; 32]);
    let responder_endpoint_id = IrohEndpointId::from_bytes([11; 32]);
    let target_manifest_id = ManifestId::from_bytes([12; 32]);
    let request_unsigned = ManifestRefreshRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        requester_account,
        requester_device_id,
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id,
        responder_account,
        responder_device_id,
        responder_device_generation: 1,
        responder_endpoint_id,
        request_nonce: ManifestRefreshRequestNonce::from_bytes([14; 32]),
        limit: 1,
    };
    let request = ManifestRefreshRequest {
        version: WireVersion::new(),
        request_id: derive_manifest_refresh_request_id(&request_unsigned).unwrap(),
        unsigned: request_unsigned,
        requester_signature: Ed25519Signature::from_bytes([15; 64]),
    };

    let mut envelopes = vec![
        governance_envelope(responder_account, 20),
        governance_envelope(responder_account, 21),
    ];
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    let target_governance_heads = GovernanceRefs::new(
        envelopes
            .iter()
            .map(|envelope| envelope.unsigned.governance_op_id)
            .collect(),
    )
    .unwrap();
    let card = route_card(
        responder_account,
        responder_device_id,
        responder_endpoint_id,
        target_manifest_id,
    );
    let entries = envelopes
        .iter()
        .map(|envelope| ManifestRefreshEvidenceEntry {
            governance_op_id: envelope.unsigned.governance_op_id,
            envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
        })
        .collect();
    let evidence = ManifestRefreshEvidenceSetHashBody::new(responder_account, entries).unwrap();
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account,
        target_manifest_id,
        target_governance_heads: target_governance_heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
        route_hash: derive_manifest_refresh_route_hash(&card).unwrap(),
        record_count: 2,
    };
    let closure_id = derive_manifest_refresh_closure_id(&closure).unwrap();

    let pages = envelopes
        .into_iter()
        .enumerate()
        .map(|(index, envelope)| {
            let complete = index == 1;
            let cursor = (!complete).then_some(envelope.unsigned.governance_op_id);
            let unsigned = ManifestRefreshPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                requester_account,
                responder_account,
                target_manifest_id,
                target_governance_heads: target_governance_heads.clone(),
                responder_device_id,
                responder_device_generation: 1,
                initiator_endpoint_id,
                responder_endpoint_id,
                closure_id,
                page_index: u32::try_from(index).unwrap(),
                envelopes: ManifestRefreshPageEnvelopes::new(vec![envelope]).unwrap(),
                next_cursor: cursor,
                complete,
                route_card: complete.then_some(card.clone()),
            };
            ManifestRefreshPage {
                version: WireVersion::new(),
                page_id: derive_manifest_refresh_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([40 + index as u8; 64]),
            }
        })
        .collect();
    (request, pages)
}

#[test]
fn request_and_pages_round_trip_and_assemble_exact_closure() {
    let (request, pages) = fixture();
    encode_canonical_body(&request).unwrap();
    encode_canonical_body(&pages[0]).unwrap();
    assert_eq!(
        request.request_id.as_bytes(),
        &[
            0xd0, 0x92, 0xa9, 0xb5, 0x0d, 0xec, 0x0e, 0xf6, 0x35, 0xb2, 0x7a, 0x8e, 0xb9, 0xec,
            0x9c, 0xdb, 0xa7, 0x57, 0xa1, 0x97, 0xe4, 0x6d, 0x9e, 0x2f, 0x4d, 0xa3, 0xf6, 0xa6,
            0x47, 0xc7, 0x7a, 0x4d
        ]
    );
    assert_eq!(
        pages[0].unsigned.closure_id.as_bytes(),
        &[
            0xb3, 0x63, 0x9b, 0x56, 0x96, 0x6e, 0x06, 0xcd, 0x60, 0xdc, 0x08, 0xc6, 0x78, 0x83,
            0xef, 0xb2, 0x16, 0x43, 0xb7, 0xa2, 0x89, 0x5a, 0x45, 0xe4, 0xbf, 0x2e, 0xff, 0xe0,
            0x5a, 0xb7, 0x5c, 0x13
        ]
    );
    assert_eq!(
        pages[0].page_id.as_bytes(),
        &[
            0x42, 0xac, 0xc9, 0x46, 0x4b, 0x9c, 0xd6, 0x04, 0x9e, 0x32, 0xac, 0xd6, 0xaf, 0x15,
            0x7c, 0xce, 0x4d, 0xaf, 0x2b, 0x3c, 0x86, 0x11, 0xf1, 0x0e, 0x1d, 0x5f, 0xa3, 0x4e,
            0x63, 0x0f, 0xcd, 0x2d
        ]
    );
    assert_eq!(
        pages[1].page_id.as_bytes(),
        &[
            0x20, 0x69, 0xdf, 0xec, 0x27, 0x1f, 0xf1, 0x90, 0xa3, 0x6d, 0x3b, 0xf8, 0x02, 0x0b,
            0x27, 0x86, 0x99, 0x63, 0x52, 0xe0, 0x7c, 0x9d, 0x20, 0x32, 0x8f, 0xf4, 0x8f, 0xc8,
            0x4d, 0x32, 0xae, 0xc4
        ]
    );
    let request_body = ManifestRefreshBody::from_request(&request).unwrap();
    let request_bytes = encode_canonical_body(&request_body).unwrap();
    assert_eq!(
        decode_canonical_body::<ManifestRefreshBody>(&request_bytes)
            .unwrap()
            .decode_request()
            .unwrap(),
        request
    );

    for page in &pages {
        let body = ManifestRefreshBody::from_page(page).unwrap();
        let bytes = encode_canonical_body(&body).unwrap();
        assert_eq!(
            decode_canonical_body::<ManifestRefreshBody>(&bytes)
                .unwrap()
                .decode_page()
                .unwrap(),
            *page
        );
    }

    let assembled = assemble_manifest_refresh_pages(&request, &pages).unwrap();
    assert_eq!(
        assembled.closure.evidence_set_hash.as_bytes(),
        &[
            0x42, 0xf9, 0x1d, 0xde, 0x4d, 0x91, 0x55, 0x97, 0xfe, 0x0e, 0xa7, 0xb4, 0x01, 0x28,
            0x03, 0x72, 0x08, 0x33, 0x37, 0x83, 0xe2, 0x03, 0x0f, 0x36, 0x73, 0x35, 0xe8, 0xbf,
            0xd0, 0x39, 0x40, 0x1a
        ]
    );
    assert_eq!(
        assembled.closure.route_hash.as_bytes(),
        &[
            0x86, 0x6b, 0x5b, 0xaf, 0x00, 0x04, 0x54, 0x67, 0x64, 0xb7, 0x90, 0x6c, 0xaf, 0x60,
            0xb1, 0xbb, 0xde, 0xda, 0x39, 0xf5, 0x17, 0xad, 0x80, 0x30, 0x7a, 0x7e, 0xbc, 0x60,
            0xa2, 0x1b, 0x2d, 0x7f
        ]
    );
    assert_eq!(assembled.envelopes.len(), 2);
    assert_eq!(assembled.closure.record_count, 2);
    assert_eq!(
        assembled.route_card,
        pages[1].unsigned.route_card.clone().unwrap()
    );
}

/// Emits deterministic refresh-closure KATs after intentional HubCard route changes.
#[test]
#[ignore]
fn emit_manifest_refresh_vectors() {
    let (request, pages) = fixture();
    let assembled = assemble_manifest_refresh_pages(&request, &pages).unwrap();
    let output = [
        format!(
            "REQUEST_ID={}",
            data_encoding::HEXLOWER.encode(request.request_id.as_bytes())
        ),
        format!(
            "CLOSURE_ID={}",
            data_encoding::HEXLOWER.encode(pages[0].unsigned.closure_id.as_bytes())
        ),
        format!(
            "FIRST_PAGE_ID={}",
            data_encoding::HEXLOWER.encode(pages[0].page_id.as_bytes())
        ),
        format!(
            "SECOND_PAGE_ID={}",
            data_encoding::HEXLOWER.encode(pages[1].page_id.as_bytes())
        ),
        format!(
            "EVIDENCE_SET_HASH={}",
            data_encoding::HEXLOWER.encode(assembled.closure.evidence_set_hash.as_bytes())
        ),
        format!(
            "ROUTE_HASH={}",
            data_encoding::HEXLOWER.encode(assembled.closure.route_hash.as_bytes())
        ),
    ]
    .join("\n");

    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, format!("{output}\n")).unwrap();
    } else {
        println!("{output}");
    }
}

#[test]
fn assembly_rejects_reordering_and_route_tamper() {
    let (request, pages) = fixture();
    let mut reordered = pages.clone();
    reordered.swap(0, 1);
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &reordered),
        Err(ManifestRefreshShapeError::InvalidPagination)
    );

    let mut tampered = pages;
    let card = tampered[1].unsigned.route_card.as_mut().unwrap();
    card.unsigned.rotation_epoch += 1;
    tampered[1].page_id = derive_manifest_refresh_page_id(&tampered[1].unsigned).unwrap();
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &tampered),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn assembly_rejects_target_head_missing_from_closure() {
    let (request, mut pages) = fixture();
    let missing = hub_core::ids::GovernanceOpId::from_bytes([99; 32]);
    let heads = GovernanceRefs::new(vec![missing]).unwrap();
    for page in &mut pages {
        page.unsigned.target_governance_heads = heads.clone();
        page.page_id = derive_manifest_refresh_page_id(&page.unsigned).unwrap();
    }
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &pages),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn assembly_rejects_unreachable_extra_governance_operation() {
    let (request, mut pages) = fixture();
    let target = pages[1].unsigned.envelopes.as_slice()[0]
        .unsigned
        .governance_op_id;
    let heads = GovernanceRefs::new(vec![target]).unwrap();
    let envelopes = pages
        .iter()
        .flat_map(|page| page.unsigned.envelopes.as_slice().iter())
        .cloned()
        .collect::<Vec<_>>();
    let evidence = ManifestRefreshEvidenceSetHashBody::new(
        request.unsigned.responder_account,
        envelopes
            .iter()
            .map(|envelope| ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    let route_card = pages[1].unsigned.route_card.clone().unwrap();
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account: request.unsigned.responder_account,
        target_manifest_id: pages[0].unsigned.target_manifest_id,
        target_governance_heads: heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
        route_hash: derive_manifest_refresh_route_hash(&route_card).unwrap(),
        record_count: 2,
    };
    let closure_id = derive_manifest_refresh_closure_id(&closure).unwrap();
    for page in &mut pages {
        page.unsigned.target_governance_heads = heads.clone();
        page.unsigned.closure_id = closure_id;
        page.page_id = derive_manifest_refresh_page_id(&page.unsigned).unwrap();
    }
    assert_eq!(
        assemble_manifest_refresh_pages(&request, &pages),
        Err(ManifestRefreshShapeError::InvalidClosure)
    );
}

#[test]
fn request_rejects_zero_sentinels() {
    let (request, _) = fixture();
    let mut zero_nonce = request.unsigned.clone();
    zero_nonce.request_nonce = ManifestRefreshRequestNonce::from_bytes([0; 32]);
    assert_eq!(
        zero_nonce.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
    let mut zero_account = request.unsigned;
    zero_account.requester_account = AccountId::from_bytes([0; 32]);
    assert_eq!(
        zero_account.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
}

#[test]
fn same_account_refresh_requires_distinct_device_selector() {
    let (request, _) = fixture();
    let mut same_account = request.unsigned;
    same_account.requester_account = same_account.responder_account;
    assert!(same_account.validate_shape().is_ok());
    same_account.requester_device_id = same_account.responder_device_id;
    same_account.requester_device_generation = same_account.responder_device_generation;
    assert_eq!(
        same_account.validate_shape(),
        Err(ManifestRefreshShapeError::InvalidRequest)
    );
}
