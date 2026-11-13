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
            0x9c, 0x24, 0x20, 0x28, 0xc4, 0xf5, 0x30, 0xc9, 0x75, 0x24, 0x1d, 0x81, 0xbb, 0x54,
            0xc5, 0xc5, 0xf8, 0xbb, 0x9b, 0x23, 0xcb, 0xe3, 0xb7, 0x2f, 0xae, 0x59, 0xd8, 0xfd,
            0x04, 0xfe, 0xa3, 0xe5,
        ]
    );
    assert_eq!(
        derive_peer_governance_closure_id(&closure)
            .unwrap()
            .as_bytes(),
        &[
            0x5e, 0x54, 0x41, 0xc8, 0xa7, 0x54, 0xf3, 0xc9, 0xee, 0x82, 0xd9, 0x33, 0xcd, 0x8c,
            0x86, 0xba, 0x18, 0xac, 0x87, 0xbf, 0x9b, 0x5d, 0x2d, 0xc8, 0x80, 0x29, 0xef, 0xb8,
            0x26, 0x02, 0x60, 0xb2,
        ]
    );
    assert_eq!(
        page.page_id.as_bytes(),
        &[
            0xc3, 0x18, 0xfc, 0x14, 0x43, 0x6c, 0x6a, 0xe2, 0x0e, 0x6e, 0x0d, 0x6d, 0x8a, 0x53,
            0xa4, 0x93, 0x80, 0x13, 0xe9, 0xa1, 0x8f, 0x80, 0xd2, 0x5e, 0x5b, 0xeb, 0x09, 0xda,
            0xda, 0x61, 0x4d, 0x3f,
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

/// An operation this build does not know, with a correct identity.
fn unknown_envelope(peer_account: AccountId, kind: u16, marker: u8) -> GovernanceEnvelope {
    let mut envelope = envelope(peer_account, marker);
    let body = &mut envelope.unsigned.id_body;
    body.action_kind = GovernanceActionKind::from_code(kind).unwrap();
    body.action_schema_version = 9;
    body.action_payload = BoundedBytes::new(vec![marker; 7]).unwrap();
    envelope.unsigned.governance_op_id = derive_governance_op_id(body).unwrap();
    envelope
}

#[test]
fn a_page_passes_unknown_operations_through_and_still_checks_their_identity() {
    let (closure, mut envelopes) = closure();
    let peer = closure.peer_account;
    let mut unknown_signer = unknown_envelope(peer, 6, 21);
    unknown_signer.signer = hub_core::governance::GovernanceSigner::Unknown { code: 9, key: None };
    envelopes.extend([
        unknown_envelope(peer, 6, 22),
        unknown_envelope(peer, 7, 23),
        unknown_signer,
    ]);
    envelopes.sort_by_key(|value| value.unsigned.governance_op_id);
    let request = request(&closure);
    let carried = page(&request, &closure, envelopes.clone(), true);
    let bytes = encode_canonical_body(&carried).unwrap();
    assert_eq!(
        decode_canonical_body::<PeerGovernancePage>(&bytes).unwrap(),
        carried
    );

    // Structure stays checked: an unknown operation under a wrong identity is malformed.
    let index = envelopes
        .iter()
        .position(|value| value.unsigned.id_body.action_kind.code() == 7)
        .unwrap();
    envelopes[index].unsigned.id_body.action_payload = BoundedBytes::new(vec![0; 3]).unwrap();
    let mut broken = carried;
    broken.unsigned.envelopes = BoundedVec::new(envelopes).unwrap();
    assert!(derive_peer_governance_page_id(&broken.unsigned).is_err());
    assert!(encode_canonical_body(&broken).is_err());
}
