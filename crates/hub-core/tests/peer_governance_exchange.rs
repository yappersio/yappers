#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestAuthorityEvidenceSetHash,
        ManifestId, PeerGovernanceEvidenceSetHash, PeerGovernancePageId, PeerGovernanceRequestId,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthoritySubject,
        derive_manifest_authority_binding_id,
    },
    message::MessageType,
    peer_governance_exchange::{
        MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES, MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES,
        PeerGovernanceBody, PeerGovernanceClosureIdBody, PeerGovernancePage,
        PeerGovernancePageUnsigned, PeerGovernanceRequest, PeerGovernanceRequestUnsigned,
        derive_peer_governance_closure_id, derive_peer_governance_page_id,
        derive_peer_governance_request_id,
    },
    wire::{Ed25519Signature, GovernanceActionKind, PeerGovernanceRequestNonce, WireVersion},
};

fn envelope(peer_account: AccountId, marker: u8) -> GovernanceEnvelope {
    let revoked = DeviceRevokedWithLanesPayload {
        ext: Default::default(),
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
        account_id: peer_account,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&revoked).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([marker + 10; 64]),
    }
}

fn closure() -> (PeerGovernanceClosureIdBody, Vec<GovernanceEnvelope>) {
    let local_account = AccountId::from_bytes([1; 32]);
    let peer_account = AccountId::from_bytes([2; 32]);
    let mut envelopes = vec![envelope(peer_account, 3), envelope(peer_account, 4)];
    envelopes.sort_by_key(|value| value.unsigned.governance_op_id);
    let targets = envelopes
        .iter()
        .map(|value| value.unsigned.governance_op_id)
        .collect();
    (
        PeerGovernanceClosureIdBody {
            version: WireVersion::new(),
            local_account,
            peer_account,
            target_manifest_id: ManifestId::from_bytes([5; 32]),
            target_governance_op_ids: BoundedVec::new(targets).unwrap(),
            evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([6; 32]),
            record_count: 2,
        },
        envelopes,
    )
}

fn request(closure: &PeerGovernanceClosureIdBody) -> PeerGovernanceRequest {
    let unsigned = PeerGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        local_account: closure.local_account,
        peer_account: closure.peer_account,
        target_manifest_id: closure.target_manifest_id,
        target_governance_op_ids: closure.target_governance_op_ids.clone(),
        requester_device_id: DeviceId::from_bytes([7; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([8; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([10; 32]),
        request_nonce: PeerGovernanceRequestNonce::from_bytes([11; 32]),
        limit: 2,
    };
    PeerGovernanceRequest {
        version: WireVersion::new(),
        request_id: derive_peer_governance_request_id(&unsigned).unwrap(),
        unsigned,
        requester_signature: Ed25519Signature::from_bytes([12; 64]),
    }
}

fn page(
    request: &PeerGovernanceRequest,
    closure: &PeerGovernanceClosureIdBody,
    envelopes: Vec<GovernanceEnvelope>,
    complete: bool,
) -> PeerGovernancePage {
    let unsigned = PeerGovernancePageUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request.request_id,
        request_nonce: request.unsigned.request_nonce,
        local_account: closure.local_account,
        peer_account: closure.peer_account,
        target_manifest_id: closure.target_manifest_id,
        responder_device_id: DeviceId::from_bytes([13; 32]),
        responder_device_generation: 1,
        responder_manifest_id: ManifestId::from_bytes([14; 32]),
        initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
        responder_endpoint_id: request.unsigned.responder_endpoint_id,
        closure_id: derive_peer_governance_closure_id(closure).unwrap(),
        page_index: 0,
        next_cursor: (!complete).then(|| envelopes.last().unwrap().unsigned.governance_op_id),
        envelopes: BoundedVec::new(envelopes).unwrap(),
        complete,
    };
    PeerGovernancePage {
        version: WireVersion::new(),
        page_id: derive_peer_governance_page_id(&unsigned).unwrap(),
        unsigned,
        responder_signature: Ed25519Signature::from_bytes([15; 64]),
    }
}

fn authority(request: &PeerGovernanceRequest) -> ManifestAuthorityCarrier {
    let unsigned = ManifestAuthorityBindingUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::PeerGovernance(request.request_id),
        signer_device_id: request.unsigned.requester_device_id,
        signer_device_generation: request.unsigned.requester_device_generation,
        commitment: ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: request.unsigned.local_account,
            target_manifest_id: request.unsigned.requester_manifest_id,
            target_manifest_generation: 1,
            target_governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([31; 32])])
                .unwrap(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([32; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        },
    };
    ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([33; 64]),
        },
        inline_manifest_proof: None,
    }
}

fn refresh_authority_binding_id(authority: &mut ManifestAuthorityCarrier) {
    authority.binding.binding_id =
        derive_manifest_authority_binding_id(&authority.binding.unsigned).unwrap();
}

fn assert_request_authority_rejected(
    request: &PeerGovernanceRequest,
    manifest_authority: ManifestAuthorityCarrier,
) {
    assert!(PeerGovernanceBody::from_request(request, manifest_authority.clone()).is_err());
    let mut body = PeerGovernanceBody::from_request(request, authority(request)).unwrap();
    body.manifest_authority = Some(manifest_authority);
    assert!(body.decode_request().is_err());
}

#[test]
fn request_and_page_round_trip_inside_typed_carriers() {
    let (closure, envelopes) = closure();
    let request = request(&closure);
    let authority = authority(&request);
    let request_body = PeerGovernanceBody::from_request(&request, authority.clone()).unwrap();
    let bytes = encode_canonical_body(&request_body).unwrap();
    assert_eq!(
        hub_core::limits::max_body_bytes(MessageType::PeerGovernance),
        MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES
    );
    assert_eq!(
        MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES,
        MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
            + hub_core::limits::MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
            + 128
    );
    assert!(bytes.len() <= MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES);
    assert_eq!(
        decode_canonical_body::<PeerGovernanceBody>(&bytes)
            .unwrap()
            .decode_request()
            .unwrap(),
        request
    );
    let carrierless = PeerGovernanceBody {
        manifest_authority: None,
        ..request_body.clone()
    };
    assert!(encode_canonical_body(&carrierless).is_err());
    let mut malformed_authority = authority.clone();
    malformed_authority.binding.binding_id =
        hub_core::ids::ManifestAuthorityBindingId::from_bytes([34; 32]);
    assert!(PeerGovernanceBody::from_request(&request, malformed_authority).is_err());

    let page = page(&request, &closure, envelopes, true);
    encode_canonical_body(&page).unwrap();
    let page_body = PeerGovernanceBody::from_page(&page).unwrap();
    let bytes = encode_canonical_body(&page_body).unwrap();
    assert_eq!(
        decode_canonical_body::<PeerGovernanceBody>(&bytes)
            .unwrap()
            .decode_page()
            .unwrap(),
        page
    );
    let page_with_authority = PeerGovernanceBody {
        manifest_authority: Some(authority),
        ..page_body
    };
    assert!(encode_canonical_body(&page_with_authority).is_err());

    assert_eq!(
        request.request_id.as_bytes(),
        &[
            0x66, 0x59, 0x68, 0x92, 0x2d, 0xf8, 0x38, 0x40, 0x7c, 0x0e, 0xe7, 0x7a, 0x7b, 0xdf,
            0x43, 0x17, 0x35, 0x56, 0xc5, 0x2c, 0x5a, 0x26, 0xaa, 0x3c, 0x51, 0x83, 0x42, 0x60,
            0x3c, 0x4f, 0x50, 0x6a,
        ]
    );
    assert_eq!(
        derive_peer_governance_closure_id(&closure)
            .unwrap()
            .as_bytes(),
        &[
            0x68, 0xbe, 0xd2, 0x27, 0x53, 0xe9, 0x65, 0xa6, 0x08, 0x25, 0xa1, 0xa1, 0x20, 0xf7,
            0x02, 0xc2, 0x8e, 0xac, 0x02, 0x4b, 0x24, 0xb4, 0xcd, 0xa2, 0x8b, 0x45, 0xac, 0xda,
            0x15, 0x29, 0x8e, 0x07,
        ]
    );
    assert_eq!(
        page.page_id.as_bytes(),
        &[
            0xc1, 0x92, 0x95, 0xc5, 0x57, 0x56, 0x29, 0x6b, 0x4b, 0x2a, 0xf9, 0x6a, 0x2a, 0xb1,
            0xd2, 0xfb, 0xa0, 0x21, 0xf2, 0x80, 0x46, 0xc6, 0x24, 0x99, 0x1a, 0x67, 0xd6, 0x74,
            0x62, 0xeb, 0xc1, 0xcd,
        ]
    );
}

#[test]
fn request_authority_cross_binds_peer_governance_request() {
    let (closure, _) = closure();
    let request = request(&closure);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.subject =
        ManifestAuthoritySubject::PeerGovernance(PeerGovernanceRequestId::from_bytes([40; 32]));
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.signer_device_id = DeviceId::from_bytes([41; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.signer_device_generation = 2;
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority.binding.unsigned.commitment.account_id = AccountId::from_bytes([42; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);

    let mut manifest_authority = authority(&request);
    manifest_authority
        .binding
        .unsigned
        .commitment
        .target_manifest_id = ManifestId::from_bytes([43; 32]);
    refresh_authority_binding_id(&mut manifest_authority);
    assert_request_authority_rejected(&request, manifest_authority);
}

#[test]
fn identifiers_targets_envelopes_and_cursor_fail_closed() {
    let (closure, envelopes) = closure();
    let request = request(&closure);
    let mut wrong_request = request.clone();
    wrong_request.request_id = PeerGovernanceRequestId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_request).is_err());

    let mut wrong_closure = closure.clone();
    let mut reversed = wrong_closure.target_governance_op_ids.into_inner();
    reversed.reverse();
    wrong_closure.target_governance_op_ids = BoundedVec::new(reversed).unwrap();
    assert!(derive_peer_governance_closure_id(&wrong_closure).is_err());

    let mut wrong_page = page(&request, &closure, envelopes.clone(), false);
    wrong_page.unsigned.next_cursor = None;
    wrong_page.page_id = PeerGovernancePageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());

    let mut wrong_page = page(&request, &closure, envelopes, true);
    let mut reversed = wrong_page.unsigned.envelopes.into_inner();
    reversed.reverse();
    wrong_page.unsigned.envelopes = BoundedVec::new(reversed).unwrap();
    wrong_page.page_id = PeerGovernancePageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());
}

#[test]
fn empty_targets_and_empty_pages_fail_closed() {
    let (mut closure, envelopes) = closure();
    let valid_closure = closure.clone();
    closure.target_governance_op_ids = BoundedVec::<GovernanceOpId, 512>::new(Vec::new()).unwrap();
    assert!(derive_peer_governance_closure_id(&closure).is_err());

    let request = request(&valid_closure);
    let mut wrong_page = page(&request, &valid_closure, envelopes, true);
    wrong_page.unsigned.envelopes = BoundedVec::new(Vec::new()).unwrap();
    wrong_page.page_id = PeerGovernancePageId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&wrong_page).is_err());
}
