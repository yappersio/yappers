//! 6e E1: the join link kinds' codes and golden bytes, the invite's link
//! field, the possession body, the join request's proof field and the
//! join-request relay frame; 6e E2: the work a link device asks and the
//! request's work field.

#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    governance::{
        DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceRefs, GovernanceUnsigned,
    },
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, RoomId, RoomOperationId},
    limits::{
        GOVERNANCE_HEADS_PARENTS, ROOM_JOIN_LINK_MAX_USES, ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES,
        ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES, ROOM_JOIN_LINK_REQUEST_BYTES,
        ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES,
        ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES,
    },
    pairing_bootstrap::PairingBootstrapHash,
    request_work::RequestWork,
    room_join_link::*,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, RoomScopedControlKind,
        RoomTargetInviteAction, RoomTargetInviteExt,
    },
    room_scoped_session::{
        JoinLinkRequestExt, RoomScopedFrame, RoomScopedFrameKind, RoomScopedJoinLinkResult,
        RoomScopedRelayedJoinRequest,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind,
        RoomScopedSessionTranscriptDigest, WireVersion, X25519PublicKey,
    },
};

fn created(expires_at_ms: Option<u64>, max_uses: Option<u16>) -> RoomJoinLinkCreatedAction {
    RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes([0x11; 32]),
        expires_at_ms,
        max_uses,
        requires_approval: true,
        ext: Default::default(),
    }
}

fn invite(link: Option<RoomOperationId>) -> RoomTargetInviteAction {
    RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes([3; 32]),
        invite_nonce: [4; 32],
        expires_at_ms: 9,
        ext: RoomTargetInviteExt {
            link,
            ..RoomTargetInviteExt::default()
        },
    }
}

fn space_topic() -> hub_core::ids::RoomScopeId {
    derive_room_scope_id(&RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    })
    .unwrap()
}

/// TH-36: the root-signed authorization of device `[7; 32]` of `account`, with `parents`
/// parents. Its signature is a shape only.
fn authorization(account: AccountId, parents: usize) -> GovernanceEnvelope {
    let payload = encode_canonical_body(&DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([7; 32]),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([8; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([9; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([10; 32]),
    })
    .unwrap();
    let parents = (0..parents)
        .map(|index| GovernanceOpId::from_bytes([u8::try_from(index).unwrap(); 32]))
        .collect();
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: GovernanceOpId::from_bytes([12; 32]),
            id_body: GovernanceOpIdBody {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: account,
                parents: GovernanceRefs::new(parents).unwrap(),
                logical_height: u64::MAX,
                action_kind: GovernanceActionKind::AUTHORIZE,
                action_schema_version: u16::MAX,
                action_payload: BoundedBytes::new(payload).unwrap(),
            },
        },
        signature: Ed25519Signature::from_bytes([13; 64]),
    }
}

/// TH-36: the own `DEVICE_ACTIVATED` of device `[7; 32]` of `account` under `authorization`,
/// with `parents` parents. Its signature is a shape only.
fn activation(
    account: AccountId,
    authorization: &GovernanceEnvelope,
    parents: usize,
) -> GovernanceEnvelope {
    let payload = encode_canonical_body(&DeviceActivatedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        device_id: DeviceId::from_bytes([7; 32]),
        device_generation: 1,
        authorization_op_id: authorization.unsigned.governance_op_id,
        bootstrap_hash: PairingBootstrapHash::from_bytes([15; 32]),
    })
    .unwrap();
    let parents = (0..parents)
        .map(|index| GovernanceOpId::from_bytes([u8::try_from(index).unwrap(); 32]))
        .collect();
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Device {
            signing_public_key: Ed25519PublicKey::from_bytes([8; 32]),
        },
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: GovernanceOpId::from_bytes([16; 32]),
            id_body: GovernanceOpIdBody {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: account,
                parents: GovernanceRefs::new(parents).unwrap(),
                logical_height: u64::MAX,
                action_kind: GovernanceActionKind::DEVICE_ACTIVATED,
                action_schema_version: 1,
                action_payload: BoundedBytes::new(payload).unwrap(),
            },
        },
        signature: Ed25519Signature::from_bytes([17; 64]),
    }
}

/// `signed`'s request from a paired device: a pairing authorization (schema 2) and the
/// device's own activation of it, each with `parents` parents.
fn paired(signed: &mut SignedRoomJoinLinkRequest, parents: usize) {
    let account = signed.statement.requester_account_id;
    let mut authorization = authorization(account, parents);
    authorization.unsigned.id_body.action_schema_version = 2;
    signed.device_activation = Some(activation(account, &authorization, parents));
    signed.device_authorization = authorization;
}

/// TH-36: a join request of `account` as its device would sign it. The signatures are shapes
/// only; `hub_crypto` checks them.
fn signed(account: u8, note: Option<&str>) -> SignedRoomJoinLinkRequest {
    let account = AccountId::from_bytes([account; 32]);
    SignedRoomJoinLinkRequest {
        statement: RoomJoinLinkRequestStatement {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            requester_account_id: account,
            device_id: DeviceId::from_bytes([7; 32]),
            device_generation: 1,
            link_operation_id: RoomOperationId::from_bytes([6; 32]),
            requested_at_ms: 1_000,
            display_name: Some(BoundedString::new("Ada".to_owned()).unwrap()),
            note: note.map(|note| BoundedString::new(note.to_owned()).unwrap()),
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([14; 64]),
        device_authorization: authorization(account, 1),
        device_activation: None,
    }
}

fn relayed(account: u8, note: Option<&str>) -> RoomScopedRelayedJoinRequest {
    RoomScopedRelayedJoinRequest {
        request: signed(account, note),
        denied: false,
    }
}

fn relay(entries: Vec<RoomScopedRelayedJoinRequest>) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinRequestRelay {
            topic: space_topic(),
            entries: BoundedVec::new(entries).unwrap(),
            ext: Default::default(),
        },
    }
}

#[test]
fn join_link_kinds_are_ignorable_known_codes() {
    for (code, kind) in [
        (
            JOIN_LINK_CREATED_KIND_CODE,
            RoomScopedControlKind::JOIN_LINK_CREATED,
        ),
        (
            JOIN_LINK_REVOKED_KIND_CODE,
            RoomScopedControlKind::JOIN_LINK_REVOKED,
        ),
    ] {
        assert_eq!(
            code % 2,
            0,
            "an older build stores a link record without effect"
        );
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
    assert_eq!(
        [JOIN_LINK_CREATED_KIND_CODE, JOIN_LINK_REVOKED_KIND_CODE],
        [42, 44]
    );
}

#[test]
fn the_statement_region_is_signed() {
    let first = signed(1, None).statement;
    let mut second = first.clone();
    // One unknown even field, as a newer build might add to the statement.
    second.ext = postcard::from_bytes(&[5, 0xe0, 0xd4, 0x03, 1, 0x5a]).unwrap();
    assert_ne!(
        encode_canonical_body(&first).unwrap(),
        encode_canonical_body(&second).unwrap()
    );
}

#[test]
fn a_request_has_no_region_of_its_own() {
    let mut bytes = encode_canonical_body(&signed(1, None)).unwrap();
    bytes.extend_from_slice(&[2, 0x78, 0]);
    assert!(decode_canonical_body::<SignedRoomJoinLinkRequest>(&bytes).is_err());
}

#[test]
fn join_link_bodies_have_exact_golden_bytes() {
    let action = created(Some(1_000), Some(5));
    let mut golden = vec![1];
    golden.extend([0x11; 32]);
    golden.extend([1, 0xe8, 0x07, 1, 5, 1]);
    assert_eq!(encode_canonical_body(&action).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&golden).unwrap(),
        action
    );

    let open = RoomJoinLinkCreatedAction {
        requires_approval: false,
        ..created(None, None)
    };
    let mut golden = vec![1];
    golden.extend([0x11; 32]);
    golden.extend([0, 0, 0]);
    assert_eq!(encode_canonical_body(&open).unwrap(), golden);

    let revoked = RoomJoinLinkRevokedAction {
        version: WireVersion::new(),
        link_operation_id: RoomOperationId::from_bytes([0x22; 32]),
        ext: Default::default(),
    };
    let mut golden = vec![1];
    golden.extend([0x22; 32]);
    assert_eq!(encode_canonical_body(&revoked).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkRevokedAction>(&golden).unwrap(),
        revoked
    );

    let possession = RoomJoinLinkPossession {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        link_operation_id: RoomOperationId::from_bytes([2; 32]),
        transcript_digest: RoomScopedSessionTranscriptDigest::from_bytes([3; 32]),
    };
    let mut golden = vec![1];
    golden.extend([1; 32]);
    golden.extend([2; 32]);
    golden.extend([3; 32]);
    assert_eq!(encode_canonical_body(&possession).unwrap(), golden);
    assert_eq!(
        golden.len(),
        RoomJoinLinkPossession::MAX_BODY_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
}

/// The mirror role is a critical field 3 the server mirror feature will use.
/// Today it parses, round-trips and validates, but it changes nothing else.
#[test]
fn a_join_link_mirror_role_round_trips_and_must_be_nonzero() {
    let role = RoomOperationId::from_bytes([0x55; 32]);
    let mut with_role = created(None, Some(1));
    with_role.ext.mirror_role = Some(role);
    let encoded = encode_canonical_body(&with_role).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&encoded).unwrap(),
        with_role
    );

    let plain = created(None, Some(1));
    assert!(plain.ext.mirror_role.is_none());
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&encode_canonical_body(&plain).unwrap())
            .unwrap(),
        plain
    );

    let mut zero_role = created(None, Some(1));
    zero_role.ext.mirror_role = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&zero_role).is_err());
}

/// An unknown even extension still leaves the link readable and applicable;
/// an unknown critical one is unknown exactly as before this field existed.
#[test]
fn unknown_join_link_extension_fields_keep_the_forward_compat_rule() {
    let mut even = created(None, Some(1));
    even.ext = postcard::from_bytes(&[3, 6, 1, 0xAA]).unwrap();
    let encoded = encode_canonical_body(&even).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&encoded).unwrap(),
        even
    );
    let control = RoomScopedControlAction::join_link_created(&even).unwrap();
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::JoinLinkCreated(action)) if action == even
    ));

    let mut critical = created(None, Some(1));
    critical.ext = postcard::from_bytes(&[3, 7, 1, 0xAA]).unwrap();
    let encoded = encode_canonical_body(&critical).unwrap();
    assert!(matches!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&encoded),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(7)))
    ));
}

#[test]
fn a_use_limit_above_the_product_limit_decodes() {
    let value = created(None, Some(ROOM_JOIN_LINK_MAX_USES + 1));
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomJoinLinkCreatedAction>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_zero_use_limit_is_refused() {
    assert!(encode_canonical_body(&created(None, Some(0))).is_err());
}

#[test]
fn join_link_bodies_refuse_malformed_shapes() {
    assert!(encode_canonical_body(&created(Some(0), None)).is_err());
    assert!(encode_canonical_body(&created(None, Some(0))).is_err());
    encode_canonical_body(&created(None, Some(ROOM_JOIN_LINK_MAX_USES + 1))).unwrap();
    encode_canonical_body(&created(None, Some(ROOM_JOIN_LINK_MAX_USES))).unwrap();
    let zero_key = RoomJoinLinkCreatedAction {
        link_key: Ed25519PublicKey::from_bytes([0; 32]),
        ..created(None, None)
    };
    assert!(encode_canonical_body(&zero_key).is_err());
    let zero_link = RoomJoinLinkRevokedAction {
        version: WireVersion::new(),
        link_operation_id: RoomOperationId::from_bytes([0; 32]),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&zero_link).is_err());
    assert!(encode_canonical_body(&invite(Some(RoomOperationId::from_bytes([0; 32])))).is_err());
}

#[test]
fn join_link_controls_decode_as_their_own_actions() {
    let control = RoomScopedControlAction::join_link_created(&created(None, Some(1))).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::JOIN_LINK_CREATED);
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::JoinLinkCreated(action))
            if action == created(None, Some(1))
    ));
    let revoked = RoomJoinLinkRevokedAction {
        version: WireVersion::new(),
        link_operation_id: RoomOperationId::from_bytes([5; 32]),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::join_link_revoked(&revoked).unwrap();
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::JoinLinkRevoked(action)) if action == revoked
    ));
}

/// An invite without a link keeps its bytes; the link is field 3 of its
/// region, critical, so a build that does not know it cannot read the
/// invite as a plain one.
#[test]
fn an_invite_names_its_link_in_a_critical_field() {
    let plain = encode_canonical_body(&invite(None)).unwrap();
    let mut golden = vec![1];
    golden.extend([3; 32]);
    golden.extend([4; 32]);
    golden.push(9);
    assert_eq!(plain, golden);

    let link = RoomOperationId::from_bytes([7; 32]);
    let linked = encode_canonical_body(&invite(Some(link))).unwrap();
    let mut golden = plain.clone();
    golden.extend([34, 3, 32]);
    golden.extend([7; 32]);
    assert_eq!(linked, golden);
    assert_eq!(
        decode_canonical_body::<RoomTargetInviteAction>(&linked).unwrap(),
        invite(Some(link))
    );

    // Field 7 is unknown to this build and odd: the invite is unknown.
    // (Field 5 is the invite generation since the moderation pack.)
    let mut critical = plain;
    critical.extend([3, 7, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<RoomTargetInviteAction>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(7)))
    ));
}

#[test]
fn a_join_link_request_carries_its_proof_in_field_five() {
    let proof = RoomJoinLinkProof {
        link_operation_id: RoomOperationId::from_bytes([8; 32]),
        signature: Ed25519Signature::from_bytes([9; 64]),
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkRequest {
            display_name: None,
            ext: JoinLinkRequestExt {
                proof: Some(proof),
                ..JoinLinkRequestExt::default()
            },
        },
    };
    let encoded = encode_canonical_body(&frame).unwrap();
    // Tag 14, no name, then the region: one entry, field 5, 96 bytes.
    let mut golden = vec![1, 14, 0, 98, 5, 96];
    golden.extend([8; 32]);
    golden.extend([9; 64]);
    assert_eq!(encoded, golden);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        frame
    );

    let unsigned = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkRequest {
            display_name: None,
            ext: JoinLinkRequestExt {
                proof: Some(RoomJoinLinkProof {
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ..proof
                }),
                ..JoinLinkRequestExt::default()
            },
        },
    };
    assert!(encode_canonical_body(&unsigned).is_err());
}

/// TH-36: a join-link request carries its signed request in field 7, which
/// is critical, and only a request of its own shape.
#[test]
fn a_join_link_request_carries_its_signed_request_in_field_seven() {
    let request = |signed: SignedRoomJoinLinkRequest| RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkRequest {
            display_name: Some(BoundedString::new("Ada".to_owned()).unwrap()),
            ext: JoinLinkRequestExt {
                request: Some(Box::new(signed)),
                ..JoinLinkRequestExt::default()
            },
        },
    };
    let frame = request(signed(2, Some("hello")));
    let encoded = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        frame
    );
    let mut unsigned = signed(2, None);
    unsigned.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(encode_canonical_body(&request(unsigned)).is_err());
}

#[test]
fn join_work_travels_as_an_answer_and_in_field_six() {
    let work = RoomJoinLinkWork {
        seed: [3; 32],
        work: RequestWork { nonce: [4; 16] },
    };
    let request = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkRequest {
            display_name: None,
            ext: JoinLinkRequestExt {
                work: Some(work),
                ..JoinLinkRequestExt::default()
            },
        },
    };
    let encoded = encode_canonical_body(&request).unwrap();
    // Tag 14, no name, then the region: one entry, field 6, 48 bytes.
    let mut golden = vec![1, 14, 0, 50, 6, 48];
    golden.extend([3; 32]);
    golden.extend([4; 16]);
    assert_eq!(encoded, golden);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        request
    );
    let unseeded = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkRequest {
            display_name: None,
            ext: JoinLinkRequestExt {
                work: Some(RoomJoinLinkWork {
                    seed: [0; 32],
                    ..work
                }),
                ..JoinLinkRequestExt::default()
            },
        },
    };
    assert!(encode_canonical_body(&unseeded).is_err());

    let answer = |bits: u8, seed: [u8; 32]| RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinLinkResponse {
            result: RoomScopedJoinLinkResult::WorkRequired(RoomJoinLinkWorkAsk { bits, seed }),
        },
    };
    let asked = answer(9, [5; 32]);
    let encoded = encode_canonical_body(&asked).unwrap();
    // Result tag 4, then the difficulty and the seed.
    assert_eq!(&encoded[2..4], &[4, 9]);
    assert_eq!(&encoded[4..], &[5; 32]);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        asked
    );
    for (bits, seed) in [(0, [5; 32]), (21, [5; 32]), (9, [0; 32])] {
        assert!(encode_canonical_body(&answer(bits, seed)).is_err());
    }
}

#[test]
fn a_join_request_relay_round_trips_and_refuses_bad_lists() {
    let frame = relay(vec![relayed(2, Some("hello")), relayed(5, None)]);
    let encoded = encode_canonical_body(&frame).unwrap();
    assert_eq!(&encoded[..2], &[1, 56]);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        frame
    );

    assert!(encode_canonical_body(&relay(Vec::new())).is_err());
    assert!(encode_canonical_body(&relay(vec![relayed(5, None), relayed(2, None)])).is_err());
    assert!(encode_canonical_body(&relay(vec![relayed(2, None), relayed(2, None)])).is_err());
    assert!(encode_canonical_body(&relay(vec![relayed(0, None)])).is_err());
    let mut zero_link = relayed(2, None);
    zero_link.request.statement.link_operation_id = RoomOperationId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&relay(vec![zero_link])).is_err());
    assert!(encode_canonical_body(&relay(vec![relayed(2, Some(" padded"))])).is_err());
    let mut unnamed = relayed(2, None);
    unnamed.request.statement.display_name = Some(BoundedString::new(String::new()).unwrap());
    assert!(encode_canonical_body(&relay(vec![unnamed])).is_err());
    // TH-36: an entry is its requester's signed request, carrying the root's
    // authorization of the very device that signed, of the very account.
    let mut unsigned = relayed(2, None);
    unsigned.request.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(encode_canonical_body(&relay(vec![unsigned])).is_err());
    let mut elsewhere = relayed(2, None);
    elsewhere.request.device_authorization = authorization(AccountId::from_bytes([3; 32]), 1);
    assert!(encode_canonical_body(&relay(vec![elsewhere])).is_err());
    let mut other_device = relayed(2, None);
    other_device.request.statement.device_id = DeviceId::from_bytes([8; 32]);
    assert!(encode_canonical_body(&relay(vec![other_device])).is_err());
    let mut revoking = relayed(2, None);
    revoking
        .request
        .device_authorization
        .unsigned
        .id_body
        .action_kind = GovernanceActionKind::REVOKE_WITH_LANES;
    assert!(encode_canonical_body(&relay(vec![revoking])).is_err());

    // The largest authorization a device may carry, with every parent.
    let widest = authorization(AccountId::from_bytes([2; 32]), GOVERNANCE_HEADS_PARENTS);
    assert!(
        postcard::to_allocvec(&widest).unwrap().len() <= ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES
    );
    let longest_note = "n".repeat(280);
    let full: Vec<RoomScopedRelayedJoinRequest> = (1
        ..=ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES)
        .map(|account| {
            let mut entry = relayed(u8::try_from(account).unwrap(), Some(&longest_note));
            let requester = entry.request.statement.requester_account_id;
            entry.request.device_authorization = authorization(requester, GOVERNANCE_HEADS_PARENTS);
            entry
        })
        .collect();
    let encoded = encode_canonical_body(&relay(full)).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES);

    // A paired device's request carries its activation as well, at its widest.
    let mut widest_paired = signed(2, Some(&longest_note));
    paired(&mut widest_paired, GOVERNANCE_HEADS_PARENTS);
    assert!(
        postcard::to_allocvec(widest_paired.device_activation.as_ref().unwrap())
            .unwrap()
            .len()
            <= ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES
    );
    assert!(encode_canonical_body(&widest_paired).unwrap().len() <= ROOM_JOIN_LINK_REQUEST_BYTES);
    let full: Vec<RoomScopedRelayedJoinRequest> = (1
        ..=ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES)
        .map(|account| {
            let mut entry = relayed(u8::try_from(account).unwrap(), Some(&longest_note));
            paired(&mut entry.request, GOVERNANCE_HEADS_PARENTS);
            entry
        })
        .collect();
    let encoded = encode_canonical_body(&relay(full)).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES);
}

/// TH-36: a paired device's request carries its own activation of the very authorization it
/// carries, and only a paired device's does; a request stored before the region existed
/// still reads.
#[test]
fn a_paired_devices_request_carries_its_own_activation() {
    let mut request = signed(2, None);
    let directly_owned = encode_canonical_body(&request).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedRoomJoinLinkRequest>(&directly_owned).unwrap(),
        request
    );

    paired(&mut request, 1);
    let encoded = encode_canonical_body(&request).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedRoomJoinLinkRequest>(&encoded).unwrap(),
        request
    );

    // Pending without its activation.
    let mut pending = request.clone();
    pending.device_activation = None;
    assert!(encode_canonical_body(&pending).is_err());
    // An activation beside a directly owned device's authorization.
    let mut owned = signed(2, None);
    owned.device_activation = request.device_activation.clone();
    owned
        .device_authorization
        .unsigned
        .id_body
        .action_schema_version = 1;
    assert!(encode_canonical_body(&owned).is_err());
    // An activation of another authorization, another device, or signed by the root.
    let mut other_authorization = authorization(AccountId::from_bytes([2; 32]), 1);
    other_authorization.unsigned.governance_op_id = GovernanceOpId::from_bytes([13; 32]);
    let mut elsewhere = request.clone();
    elsewhere.device_activation = Some(activation(
        request.statement.requester_account_id,
        &other_authorization,
        1,
    ));
    assert!(encode_canonical_body(&elsewhere).is_err());
    let mut other_device = request.clone();
    other_device.statement.device_id = DeviceId::from_bytes([8; 32]);
    assert!(encode_canonical_body(&other_device).is_err());
    let mut rooted = request.clone();
    rooted.device_activation.as_mut().unwrap().signer =
        hub_core::governance::GovernanceSigner::Root;
    assert!(encode_canonical_body(&rooted).is_err());
}
