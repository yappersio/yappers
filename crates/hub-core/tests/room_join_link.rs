//! 6e E1: the join link kinds' codes and golden bytes, the invite's link
//! field, the possession body, the join request's proof field and the
//! join-request relay frame; 6e E2: the work a link device asks and the
//! request's work field.

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::{AccountId, RoomId, RoomOperationId},
    limits::{
        ROOM_JOIN_LINK_MAX_USES, ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES,
        ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES,
    },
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
    wire::{Ed25519PublicKey, Ed25519Signature, RoomScopedSessionTranscriptDigest, WireVersion},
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

fn relayed(account: u8, note: Option<&str>) -> RoomScopedRelayedJoinRequest {
    RoomScopedRelayedJoinRequest {
        requester_account_id: AccountId::from_bytes([account; 32]),
        requested_at_ms: 1_000,
        link_operation_id: Some(RoomOperationId::from_bytes([6; 32])),
        display_name: Some(BoundedString::new("Ada".to_owned()).unwrap()),
        note: note.map(|note| BoundedString::new(note.to_owned()).unwrap()),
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
    assert_eq!(golden.len(), RoomJoinLinkPossession::MAX_BODY_BYTES);
}

#[test]
fn join_link_bodies_refuse_malformed_shapes() {
    assert!(encode_canonical_body(&created(Some(0), None)).is_err());
    assert!(encode_canonical_body(&created(None, Some(0))).is_err());
    assert!(encode_canonical_body(&created(None, Some(ROOM_JOIN_LINK_MAX_USES + 1))).is_err());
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

    // Field 5 is unknown to this build and odd: the invite is unknown.
    let mut critical = plain;
    critical.extend([3, 5, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<RoomTargetInviteAction>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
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
    zero_link.link_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&relay(vec![zero_link])).is_err());
    assert!(encode_canonical_body(&relay(vec![relayed(2, Some(" padded"))])).is_err());
    let mut unnamed = relayed(2, None);
    unnamed.display_name = Some(BoundedString::new(String::new()).unwrap());
    assert!(encode_canonical_body(&relay(vec![unnamed])).is_err());

    let longest_note = "n".repeat(280);
    let full: Vec<RoomScopedRelayedJoinRequest> = (1
        ..=ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES)
        .map(|account| relayed(u8::try_from(account).unwrap(), Some(&longest_note)))
        .collect();
    let encoded = encode_canonical_body(&relay(full)).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES);
}
