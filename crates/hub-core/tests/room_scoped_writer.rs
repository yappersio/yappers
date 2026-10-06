use std::collections::BTreeMap;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
        CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor,
    },
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, EncryptionKeyId, ManifestId, RoomChannelId, RoomId,
        RoomOperationId, RoomSegmentId,
    },
    limits::{
        KEY_GRANT_DEVICES_PER_ACCOUNT, ROOM_SCOPED_ANCHOR_BYTES, ROOM_SCOPED_KEYS_SEALED_GRANTS,
        ROOM_SCOPED_KEYS_SEALED_V2_GROUPS, ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES,
        ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES, SMALL_EXTENSION_BYTES,
    },
    room_operation::RoomOperationKind,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody,
        derive_room_scope_id,
    },
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::*,
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion},
};

fn writer_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::WRITER_LANE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: Some(AccountId::from_bytes([3; 32])),
        authority_grant_id: Some(RoomOperationId::from_bytes([4; 32])),
    }
}

fn lane() -> RoomScopedWriterLaneIdBody {
    RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: writer_scope(),
        device_id: DeviceId::from_bytes([6; 32]),
        device_generation: 7,
    }
}

fn segment(sequence: u64, predecessors: Vec<RoomSegmentId>) -> RoomScopedSegmentIdBody {
    RoomScopedSegmentIdBody {
        version: WireVersion::new(),
        writer_lane: lane(),
        segment_sequence: sequence,
        predecessor_segment_ids: BoundedVec::new(predecessors).unwrap(),
        branch_nonce: [8; 32],
    }
}

fn opened() -> RoomScopedWriterOpenedAction {
    RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment(1, Vec::new()),
        ext: Default::default(),
    }
}

fn proof(scope: RoomScopeIdBody) -> RoomScopeProofReference {
    RoomScopeProofReference {
        scope,
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [5; 32],
        },
    }
}

fn envelope(
    payload: Vec<u8>,
    scope: RoomScopeIdBody,
    account: u8,
    device: u8,
    device_generation: u32,
    kind: RoomOperationKind,
) -> SignedRoomScopedOperation {
    signed(envelope_body(
        payload,
        scope,
        account,
        device,
        device_generation,
        kind,
    ))
}

/// [`envelope`]'s id body, before it is derived and signed.
fn envelope_body(
    payload: Vec<u8>,
    scope: RoomScopeIdBody,
    account: u8,
    device: u8,
    device_generation: u32,
    kind: RoomOperationKind,
) -> RoomScopedOperationIdBody {
    let public = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: scope.room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let channel = RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: scope.channel_id,
        ..public
    };
    RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: AccountId::from_bytes([account; 32]),
        author_device_id: DeviceId::from_bytes([device; 32]),
        author_device_generation: device_generation,
        author_manifest_id: ManifestId::from_bytes([9; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(public),
            channel_proof: Some(proof(channel)),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: scope.authority_grant_id,
            },
        },
        created_at_ms: 1,
        operation_kind: kind,
        operation_body: BoundedBytes::new(payload).unwrap(),
    }
}

fn signed(body: RoomScopedOperationIdBody) -> SignedRoomScopedOperation {
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        },
        // The decoder deliberately makes no signature or authority claim.
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    }
}

fn valid_envelope() -> SignedRoomScopedOperation {
    envelope(
        encode_canonical_body(&opened()).unwrap(),
        writer_scope(),
        3,
        6,
        7,
        RoomOperationKind::WRITER_LANE_CONTROL,
    )
}

fn golden_vectors() -> BTreeMap<&'static str, &'static str> {
    include_str!("../../../testdata/wire-v1/scoped-writer-open-vectors.txt")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split_once('=').unwrap())
        .collect()
}

fn hex(value: &[u8]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn scoped_segment_identity_binds_lane_sequence_parents_and_nonce() {
    let base = segment(2, vec![RoomSegmentId::from_bytes([1; 32])]);
    let base_id = derive_room_scoped_segment_id(&base).unwrap();
    let mut changed = base.clone();
    changed.writer_lane.scope.room_id = RoomId::from_bytes([2; 32]);
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.writer_lane.scope.channel_id = Some(RoomChannelId::from_bytes([3; 32]));
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.writer_lane.scope.subject_account_id = Some(AccountId::from_bytes([4; 32]));
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.writer_lane.scope.authority_grant_id = Some(RoomOperationId::from_bytes([5; 32]));
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.writer_lane.device_id = DeviceId::from_bytes([7; 32]);
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.writer_lane.device_generation = 8;
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.segment_sequence = 3;
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base.clone();
    changed.predecessor_segment_ids =
        BoundedVec::new(vec![RoomSegmentId::from_bytes([2; 32])]).unwrap();
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
    changed = base;
    changed.branch_nonce = [9; 32];
    assert_ne!(derive_room_scoped_segment_id(&changed).unwrap(), base_id);
}

#[test]
fn scoped_segment_rejects_invalid_sequence_parent_and_nonce_shapes() {
    for invalid in [
        segment(0, Vec::new()),
        segment(1, vec![RoomSegmentId::from_bytes([1; 32])]),
        segment(2, Vec::new()),
        segment(2, vec![RoomSegmentId::from_bytes([0; 32])]),
        segment(
            2,
            vec![
                RoomSegmentId::from_bytes([2; 32]),
                RoomSegmentId::from_bytes([1; 32]),
            ],
        ),
        segment(
            2,
            vec![
                RoomSegmentId::from_bytes([1; 32]),
                RoomSegmentId::from_bytes([1; 32]),
            ],
        ),
    ] {
        assert!(derive_room_scoped_segment_id(&invalid).is_err());
    }
    let mut zero_nonce = segment(1, Vec::new());
    zero_nonce.branch_nonce = [0; 32];
    assert!(derive_room_scoped_segment_id(&zero_nonce).is_err());
    let mut invalid_lane = segment(1, Vec::new());
    invalid_lane.writer_lane.device_id = DeviceId::from_bytes([0; 32]);
    assert!(derive_room_scoped_segment_id(&invalid_lane).is_err());
    invalid_lane = segment(1, Vec::new());
    invalid_lane.writer_lane.device_generation = 0;
    assert!(derive_room_scoped_segment_id(&invalid_lane).is_err());
    assert!(
        BoundedVec::<RoomSegmentId, ROOM_SCOPED_SEGMENT_PREDECESSORS>::new(vec![
            RoomSegmentId::from_bytes([1; 32]);
            9
        ])
        .is_err()
    );
}

#[test]
fn opened_decoder_binds_kind_scope_and_writer_device_but_not_author_sequence_one() {
    let valid = valid_envelope();
    assert_eq!(decode_room_scoped_writer_opened(&valid).unwrap(), opened());

    let mut later_body = valid.unsigned.id_body.clone();
    later_body.author_seq = 2;
    later_body.previous_operation_id = Some(valid.unsigned.operation_id);
    assert!(decode_room_scoped_writer_opened(&signed(later_body)).is_ok());

    for action_kind in [
        RoomScopedWriterActionKind::ROLLED,
        RoomScopedWriterActionKind::REPAIRED,
    ] {
        let mut invalid = opened();
        invalid.kind = action_kind;
        let operation = envelope(
            postcard::to_allocvec(&invalid).unwrap(),
            writer_scope(),
            3,
            6,
            7,
            RoomOperationKind::WRITER_LANE_CONTROL,
        );
        assert!(decode_room_scoped_writer_opened(&operation).is_err());
    }
    let invalid_next = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment(2, vec![RoomSegmentId::from_bytes([1; 32])]),
        ext: Default::default(),
    };
    let invalid_next = envelope(
        postcard::to_allocvec(&invalid_next).unwrap(),
        writer_scope(),
        3,
        6,
        7,
        RoomOperationKind::WRITER_LANE_CONTROL,
    );
    assert!(decode_room_scoped_writer_opened(&invalid_next).is_err());

    let wrong_kind = envelope(
        encode_canonical_body(&opened()).unwrap(),
        writer_scope(),
        3,
        6,
        7,
        RoomOperationKind::MESSAGE,
    );
    assert!(decode_room_scoped_writer_opened(&wrong_kind).is_err());

    let mut wrong_scope = writer_scope();
    wrong_scope.authority_grant_id = Some(RoomOperationId::from_bytes([10; 32]));
    let mismatches = [
        envelope(
            encode_canonical_body(&opened()).unwrap(),
            wrong_scope,
            3,
            6,
            7,
            RoomOperationKind::WRITER_LANE_CONTROL,
        ),
        envelope(
            encode_canonical_body(&opened()).unwrap(),
            writer_scope(),
            3,
            7,
            7,
            RoomOperationKind::WRITER_LANE_CONTROL,
        ),
        envelope(
            encode_canonical_body(&opened()).unwrap(),
            writer_scope(),
            3,
            6,
            8,
            RoomOperationKind::WRITER_LANE_CONTROL,
        ),
    ];
    for mismatch in mismatches {
        assert!(decode_room_scoped_writer_opened(&mismatch).is_err());
    }
}

#[test]
fn scoped_writer_bodies_reject_unknown_version_kind_trailing_noncanonical_and_overbound() {
    let segment_body = segment(1, Vec::new());
    let encoded = encode_canonical_body(&segment_body).unwrap();
    let mut bad = encoded.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<RoomScopedSegmentIdBody>(&bad).is_err());
    bad = encoded.clone();
    bad.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopedSegmentIdBody>(&bad),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    let mut overlong = vec![0x81, 0];
    overlong.extend_from_slice(&encoded[1..]);
    assert!(matches!(
        decode_canonical_body::<RoomScopedSegmentIdBody>(&overlong),
        Err(CanonicalWireError::NonCanonical)
    ));

    let mut action_bytes = encode_canonical_body(&opened()).unwrap();
    action_bytes[0] = 2;
    assert!(decode_canonical_body::<RoomScopedWriterOpenedAction>(&action_bytes).is_err());
    #[derive(serde::Serialize)]
    struct UnknownAction {
        version: WireVersion,
        kind: u16,
        next_segment: RoomScopedSegmentIdBody,
    }
    let unknown = postcard::to_allocvec(&UnknownAction {
        version: WireVersion::new(),
        kind: 5,
        next_segment: segment(1, Vec::new()),
    })
    .unwrap();
    assert!(decode_canonical_body::<RoomScopedWriterOpenedAction>(&unknown).is_err());
    // Both kinds are open: any code decodes, and only the known ones are
    // known. 4 is KEYS_SEALED since ADR 0055 plan slice S46a, 5 ANCHORED
    // since P-SPACE-AUTHZ slice AZ2 and 6 KEYS_SEALED_V2 since P-KEY-BUNDLE;
    // 7 is the first unassigned code.
    let writer_kind = |code: u8| postcard::from_bytes::<RoomScopedWriterActionKind>(&[code]);
    assert!(!writer_kind(0).unwrap().is_known());
    assert_eq!(
        writer_kind(4).unwrap(),
        RoomScopedWriterActionKind::KEYS_SEALED
    );
    assert_eq!(
        writer_kind(5).unwrap(),
        RoomScopedWriterActionKind::ANCHORED
    );
    assert_eq!(
        writer_kind(6).unwrap(),
        RoomScopedWriterActionKind::KEYS_SEALED_V2
    );
    assert!(writer_kind(6).unwrap().is_known());
    assert!(!writer_kind(7).unwrap().is_known());
    let operation_kind = |code: u8| postcard::from_bytes::<RoomOperationKind>(&[code]);
    assert_eq!(
        operation_kind(7).unwrap(),
        RoomOperationKind::WRITER_LANE_CONTROL
    );
    assert!(!operation_kind(9).unwrap().is_known());
    #[derive(serde::Serialize)]
    struct UnboundedSegment {
        version: WireVersion,
        writer_lane: RoomScopedWriterLaneIdBody,
        segment_sequence: u64,
        predecessor_segment_ids: Vec<RoomSegmentId>,
        branch_nonce: [u8; 32],
    }
    let nine_predecessors = postcard::to_allocvec(&UnboundedSegment {
        version: WireVersion::new(),
        writer_lane: lane(),
        segment_sequence: 2,
        predecessor_segment_ids: (1..=9)
            .map(|byte| RoomSegmentId::from_bytes([byte; 32]))
            .collect(),
        branch_nonce: [8; 32],
    })
    .unwrap();
    assert!(decode_canonical_body::<RoomScopedSegmentIdBody>(&nine_predecessors).is_err());
    assert!(matches!(
        decode_canonical_body::<RoomScopedSegmentIdBody>(&vec![
            0;
            ROOM_SCOPED_SEGMENT_ID_BODY_BYTES
                + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomScopedWriterOpenedAction>(&vec![
            0;
            RoomScopedWriterOpenedAction::MAX_BODY_BYTES
                + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn scoped_writer_maximum_bodies_fit_frozen_bounds() {
    let mut maximum = segment(
        u64::MAX,
        (1..=ROOM_SCOPED_SEGMENT_PREDECESSORS)
            .map(|byte| RoomSegmentId::from_bytes([byte as u8; 32]))
            .collect(),
    );
    maximum.writer_lane.device_generation = u32::MAX;
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(encoded.len(), 471);
    assert_eq!(
        RoomScopedSegmentIdBody::MAX_BODY_BYTES,
        ROOM_SCOPED_SEGMENT_ID_BODY_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedSegmentIdBody>(&encoded).unwrap(),
        maximum
    );

    let mut maximum_opened = opened();
    maximum_opened.next_segment.writer_lane.device_generation = u32::MAX;
    let encoded = encode_canonical_body(&maximum_opened).unwrap();
    assert_eq!(encoded.len(), 208);
    // The bound holds the core and a whole extension region
    // (P-FORWARD-COMPAT), whose anchor (P-SPACE-AUTHZ) may be whole too.
    assert_eq!(
        RoomScopedWriterOpenedAction::MAX_BODY_BYTES,
        ROOM_SCOPED_WRITER_OPENED_ACTION_BYTES + ROOM_SCOPED_ANCHOR_BYTES + SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedWriterOpenedAction>(&encoded).unwrap(),
        maximum_opened
    );
}

#[test]
fn scoped_writer_open_matches_independent_golden_vectors() {
    let vectors = golden_vectors();
    let mut opened_segment = segment(1, Vec::new());
    opened_segment.writer_lane.device_generation = u32::MAX;
    opened_segment.branch_nonce = [9; 32];
    let segment_bytes = encode_canonical_body(&opened_segment).unwrap();
    assert_eq!(hex(&segment_bytes), vectors["opened.segment_body"]);
    assert_eq!(segment_bytes.len(), 206);
    assert_eq!(
        hex(derive_room_scoped_segment_id(&opened_segment)
            .unwrap()
            .as_bytes()),
        vectors["opened.segment_id"]
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedSegmentIdBody>(&segment_bytes).unwrap(),
        opened_segment
    );

    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: opened_segment.clone(),
        ext: Default::default(),
    };
    let action_bytes = encode_canonical_body(&action).unwrap();
    assert_eq!(hex(&action_bytes), vectors["opened.action"]);
    assert_eq!(action_bytes.len(), 208);

    let mut maximum = opened_segment.clone();
    maximum.segment_sequence = u64::MAX;
    maximum.predecessor_segment_ids = BoundedVec::new(
        (11..=18)
            .map(|byte| RoomSegmentId::from_bytes([byte; 32]))
            .collect(),
    )
    .unwrap();
    let maximum_bytes = encode_canonical_body(&maximum).unwrap();
    assert_eq!(hex(&maximum_bytes), vectors["maximum.segment_body"]);
    assert_eq!(maximum_bytes.len(), 471);
    assert_eq!(
        hex(derive_room_scoped_segment_id(&maximum).unwrap().as_bytes()),
        vectors["maximum.segment_id"]
    );

    let selected_scope = writer_scope();
    let public = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: selected_scope.room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let channel = RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: selected_scope.channel_id,
        ..public
    };
    let operation_body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: selected_scope,
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([6; 32]),
        author_device_generation: u32::MAX,
        author_manifest_id: ManifestId::from_bytes([8; 32]),
        author_seq: 2,
        previous_operation_id: Some(RoomOperationId::from_bytes([10; 32])),
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(public),
            channel_proof: Some(proof(channel)),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: selected_scope.authority_grant_id,
            },
        },
        created_at_ms: 1_000,
        operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
        operation_body: BoundedBytes::new(action_bytes.clone()).unwrap(),
    };
    let operation_body_bytes = encode_canonical_body(&operation_body).unwrap();
    assert_eq!(hex(&operation_body_bytes), vectors["opened.operation_body"]);
    let operation_id = derive_room_scoped_operation_id(&operation_body).unwrap();
    assert_eq!(hex(operation_id.as_bytes()), vectors["opened.operation_id"]);
    let unsigned = RoomScopedOperationUnsigned {
        version: WireVersion::new(),
        operation_id,
        id_body: operation_body,
    };
    assert_eq!(
        hex(&encode_canonical_body(&unsigned).unwrap()),
        vectors["opened.unsigned"]
    );
    let signed = SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    assert_eq!(decode_room_scoped_writer_opened(&signed).unwrap(), action);
}

// ADR 0055 plan slice S46a (decision 95): sealed epoch keys in the sealer's
// own writer lane.

/// A shape-valid, maximum-size grant (455 canonical bytes) from the
/// envelope's own author -- account 3, device 6 at generation 7, manifest 9
/// -- to `target_device`, of `epoch_id`: `u64::MAX` pushes the sequence
/// varint to its widest, and the target generation's varint with it.
fn keys_sealed_grant(epoch_id: ChannelKeyEpochId, target_device: u8) -> ChannelEpochKeyGrant {
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad: ChannelEpochKeyGrantAad {
                version: WireVersion::new(),
                epoch_id,
                grantor_account_id: AccountId::from_bytes([3; 32]),
                grantor_device_id: DeviceId::from_bytes([6; 32]),
                grantor_device_generation: u32::MAX,
                grantor_manifest_id: ManifestId::from_bytes([9; 32]),
                target_account_id: AccountId::from_bytes([40; 32]),
                target_device_id: DeviceId::from_bytes([target_device; 32]),
                target_device_generation: u32::MAX,
                target_manifest_id: ManifestId::from_bytes([41; 32]),
                target_encryption_key_id: EncryptionKeyId::from_bytes([42; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([43; 32]),
                grant_sequence: u64::MAX,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([45; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([46; 64]),
    }
}

fn keys_sealed(grants: usize) -> RoomScopedWriterKeysSealedAction {
    let epoch_id = ChannelKeyEpochId::from_bytes([10; 32]);
    RoomScopedWriterKeysSealedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::KEYS_SEALED,
        epoch_id,
        grants: BoundedVec::new(
            (1..=grants)
                .map(|target| keys_sealed_grant(epoch_id, target as u8))
                .collect(),
        )
        .unwrap(),
        ext: Default::default(),
    }
}

/// `action` in the lane of its grantor's device, whose generation is at
/// its largest, so the grants reach their largest encoding.
fn keys_sealed_envelope(action: &RoomScopedWriterKeysSealedAction) -> SignedRoomScopedOperation {
    envelope(
        encode_canonical_body(action).unwrap(),
        writer_scope(),
        3,
        6,
        u32::MAX,
        RoomOperationKind::WRITER_LANE_CONTROL,
    )
}

#[test]
fn keys_sealed_round_trips_at_its_exact_bound_and_matches_an_assembled_body() {
    let maximum = keys_sealed(ROOM_SCOPED_KEYS_SEALED_GRANTS);
    maximum.validate_shape().unwrap();
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(encoded.len(), ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES);
    assert_eq!(ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES, 58_276);
    // The bound holds the core and a whole extension region (P-FORWARD-COMPAT).
    assert_eq!(
        RoomScopedWriterKeysSealedAction::MAX_BODY_BYTES,
        ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES + SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedWriterKeysSealedAction>(&encoded).unwrap(),
        maximum
    );
    assert!(
        BoundedVec::<ChannelEpochKeyGrant, ROOM_SCOPED_KEYS_SEALED_GRANTS>::new(
            (0..=ROOM_SCOPED_KEYS_SEALED_GRANTS)
                .map(|_| keys_sealed_grant(ChannelKeyEpochId::from_bytes([10; 32]), 1))
                .collect()
        )
        .is_err()
    );

    // Independently assembled: V1, the kind as a one-byte varint, the epoch
    // id, a one-byte grant count and the grant's own canonical bytes.
    let one = keys_sealed(1);
    let mut assembled = vec![1, 4];
    assembled.extend_from_slice(&[10; 32]);
    assembled.push(1);
    assembled.extend_from_slice(&encode_canonical_body(&one.grants.as_slice()[0]).unwrap());
    assert_eq!(encode_canonical_body(&one).unwrap(), assembled);

    let operation = keys_sealed_envelope(&one);
    assert_eq!(
        room_scoped_writer_action_kind(&operation).unwrap(),
        RoomScopedWriterActionKind::KEYS_SEALED
    );
    assert_eq!(
        room_scoped_writer_action_kind(&valid_envelope()).unwrap(),
        RoomScopedWriterActionKind::OPENED
    );
    assert_eq!(
        decode_room_scoped_writer_keys_sealed(&operation).unwrap(),
        one
    );
    assert!(decode_room_scoped_writer_opened(&operation).is_err());
    assert!(decode_room_scoped_writer_keys_sealed(&valid_envelope()).is_err());
}

#[test]
fn keys_sealed_rejects_malformed_grant_lists() {
    let valid = keys_sealed(3);
    valid.validate_shape().unwrap();
    let invalid = |action: RoomScopedWriterKeysSealedAction| {
        assert_eq!(
            action.validate_shape(),
            Err(RoomScopedWriterShapeError::InvalidKeysSealedAction)
        );
        assert!(encode_canonical_body(&action).is_err());
    };
    let with_grants = |edit: &dyn Fn(&mut Vec<ChannelEpochKeyGrant>)| {
        let mut action = valid.clone();
        let mut grants = action.grants.into_inner();
        edit(&mut grants);
        action.grants = BoundedVec::new(grants).unwrap();
        action
    };

    invalid(RoomScopedWriterKeysSealedAction {
        epoch_id: ChannelKeyEpochId::from_bytes([0; 32]),
        ..valid.clone()
    });
    invalid(RoomScopedWriterKeysSealedAction {
        kind: RoomScopedWriterActionKind::OPENED,
        ..valid.clone()
    });
    invalid(RoomScopedWriterKeysSealedAction {
        grants: BoundedVec::new(Vec::new()).unwrap(),
        ..valid.clone()
    });
    invalid(with_grants(&|grants| {
        grants[0].unsigned.aad.target_account_id = AccountId::from_bytes([0; 32]);
    }));
    invalid(with_grants(&|grants| {
        grants[0].unsigned.aad.epoch_id = ChannelKeyEpochId::from_bytes([200; 32]);
    }));
    invalid(with_grants(&|grants| {
        grants[1].unsigned.aad.grantor_manifest_id = ManifestId::from_bytes([99; 32]);
    }));
    invalid(with_grants(&|grants| grants.swap(0, 1)));
    invalid(with_grants(&|grants| {
        grants[1].unsigned.aad.target_device_id = grants[0].unsigned.aad.target_device_id;
    }));
}

#[test]
fn keys_sealed_decoder_binds_the_lane_and_every_grantor_to_the_author() {
    let action = keys_sealed(2);
    decode_room_scoped_writer_keys_sealed(&keys_sealed_envelope(&action)).unwrap();

    // Another device of the author seals nothing it did not seal itself.
    let other_device = envelope(
        encode_canonical_body(&action).unwrap(),
        writer_scope(),
        3,
        16,
        u32::MAX,
        RoomOperationKind::WRITER_LANE_CONTROL,
    );
    assert!(matches!(
        decode_room_scoped_writer_keys_sealed(&other_device),
        Err(RoomScopedWriterShapeError::OperationContextMismatch)
    ));

    // The lane must be the author's own: the id body's own shape refuses
    // any other before an operation id exists to seal under.
    let mut foreign_lane = writer_scope();
    foreign_lane.subject_account_id = Some(AccountId::from_bytes([30; 32]));
    let foreign = envelope_body(
        encode_canonical_body(&action).unwrap(),
        foreign_lane,
        3,
        6,
        u32::MAX,
        RoomOperationKind::WRITER_LANE_CONTROL,
    );
    assert!(derive_room_scoped_operation_id(&foreign).is_err());

    // A writer-lane envelope of another broad kind is no seal.
    let message = envelope(
        encode_canonical_body(&action).unwrap(),
        writer_scope(),
        3,
        6,
        u32::MAX,
        RoomOperationKind::MESSAGE,
    );
    assert!(matches!(
        decode_room_scoped_writer_keys_sealed(&message),
        Err(RoomScopedWriterShapeError::WrongOperationKind)
    ));
}

/// One maximal compact grant of `device`: its generation at its largest and a
/// history key beside its key.
fn compact_device(device: u8) -> CompactKeyGrantDevice {
    CompactKeyGrantDevice {
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: u32::MAX,
        hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([45; 48]),
        wrapped_history_key: Some(ContentKeyCiphertext::from_bytes([46; 48])),
    }
}

fn compact_group(account: u8, devices: usize) -> CompactKeyGrantGroup {
    CompactKeyGrantGroup {
        target_account_id: AccountId::from_bytes([account; 32]),
        recipient_membership_operation_id: RoomOperationId::from_bytes([43; 32]),
        target_manifest_id: ManifestId::from_bytes([41; 32]),
        devices: BoundedVec::new(
            (1..=devices)
                .map(|device| compact_device(device as u8))
                .collect(),
        )
        .unwrap(),
    }
}

/// `groups` account groups of `devices` devices each, accounts 40 on.
fn keys_sealed_v2_groups(groups: usize, devices: usize) -> RoomScopedWriterKeysSealedV2Action {
    RoomScopedWriterKeysSealedV2Action {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::KEYS_SEALED_V2,
        epoch_id: ChannelKeyEpochId::from_bytes([10; 32]),
        groups: BoundedVec::new(
            (0..groups)
                .map(|group| compact_group(40 + group as u8, devices))
                .collect(),
        )
        .unwrap(),
        ext: Default::default(),
    }
}

fn keys_sealed_v2(devices: usize) -> RoomScopedWriterKeysSealedV2Action {
    keys_sealed_v2_groups(1, devices)
}

/// P-KEY-BUNDLE D4: an inline seal of 64 accounts of five devices each, every
/// device with a history key, fills its frozen bound exactly, and one account's
/// seal reads as V1 byte, kind 6, the epoch id, the group count and the group's
/// fields in order.
#[test]
fn keys_sealed_v2_round_trips_at_its_exact_bound_and_matches_an_assembled_body() {
    let maximum = keys_sealed_v2_groups(
        ROOM_SCOPED_KEYS_SEALED_V2_GROUPS,
        KEY_GRANT_DEVICES_PER_ACCOUNT,
    );
    maximum.validate_shape().unwrap();
    let encoded = encode_canonical_body(&maximum).unwrap();
    assert_eq!(
        encoded.len(),
        ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES
    );
    assert_eq!(ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES, 59_363);
    assert_eq!(
        RoomScopedWriterKeysSealedV2Action::MAX_BODY_BYTES,
        ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES + SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedWriterKeysSealedV2Action>(&encoded).unwrap(),
        maximum
    );
    assert!(
        BoundedVec::<CompactKeyGrantDevice, KEY_GRANT_DEVICES_PER_ACCOUNT>::new(
            (1..=KEY_GRANT_DEVICES_PER_ACCOUNT + 1)
                .map(|device| compact_device(device as u8))
                .collect()
        )
        .is_err(),
        "a sixth device of one account is never sealed"
    );

    let mut one = keys_sealed_v2(1);
    let mut group = compact_group(40, 1);
    group.devices = BoundedVec::new(vec![CompactKeyGrantDevice {
        device_generation: 7,
        wrapped_history_key: None,
        ..compact_device(1)
    }])
    .unwrap();
    one.groups = BoundedVec::new(vec![group]).unwrap();
    let mut assembled = vec![1, 6];
    assembled.extend_from_slice(&[10; 32]);
    assembled.push(1);
    assembled.extend_from_slice(&[40; 32]);
    assembled.extend_from_slice(&[43; 32]);
    assembled.extend_from_slice(&[41; 32]);
    assembled.push(1);
    assembled.extend_from_slice(&[1; 32]);
    assembled.push(7);
    assembled.extend_from_slice(&[44; 32]);
    assembled.extend_from_slice(&[45; 48]);
    assembled.push(0);
    assert_eq!(encode_canonical_body(&one).unwrap(), assembled);
}

#[test]
fn keys_sealed_v2_rejects_empty_unsorted_and_zero_groups() {
    let with_group = |group: CompactKeyGrantGroup| {
        let mut action = keys_sealed_v2(1);
        action.groups = BoundedVec::new(vec![group]).unwrap();
        action
    };
    let mut empty = compact_group(40, 1);
    empty.devices = BoundedVec::new(Vec::new()).unwrap();
    assert!(with_group(empty).validate_shape().is_err());

    let mut unsorted = compact_group(40, 1);
    unsorted.devices = BoundedVec::new(vec![compact_device(2), compact_device(1)]).unwrap();
    assert!(with_group(unsorted).validate_shape().is_err());

    let mut zero_membership = compact_group(40, 1);
    zero_membership.recipient_membership_operation_id = RoomOperationId::from_bytes([0; 32]);
    assert!(with_group(zero_membership).validate_shape().is_err());

    let mut zero_history = compact_group(40, 1);
    zero_history.devices = BoundedVec::new(vec![CompactKeyGrantDevice {
        wrapped_history_key: Some(ContentKeyCiphertext::from_bytes([0; 48])),
        ..compact_device(1)
    }])
    .unwrap();
    assert!(with_group(zero_history).validate_shape().is_err());

    let mut no_groups = keys_sealed_v2(1);
    no_groups.groups = BoundedVec::new(Vec::new()).unwrap();
    assert!(no_groups.validate_shape().is_err());
    let mut unsorted_groups = keys_sealed_v2(1);
    unsorted_groups.groups =
        BoundedVec::new(vec![compact_group(41, 1), compact_group(40, 1)]).unwrap();
    assert!(unsorted_groups.validate_shape().is_err());

    let mut wrong_kind = keys_sealed_v2(1);
    wrong_kind.kind = RoomScopedWriterActionKind::KEYS_SEALED;
    assert!(wrong_kind.validate_shape().is_err());
}

/// The V2 seal binds its lane like V1, and its grantor is the operation's
/// author.
#[test]
fn keys_sealed_v2_decoder_binds_the_lane_and_names_the_author_as_grantor() {
    let action = keys_sealed_v2(2);
    let operation = envelope(
        encode_canonical_body(&action).unwrap(),
        writer_scope(),
        3,
        6,
        7,
        RoomOperationKind::WRITER_LANE_CONTROL,
    );
    assert_eq!(
        decode_room_scoped_writer_keys_sealed_v2(&operation).unwrap(),
        action
    );
    assert_eq!(
        keys_sealed_v2_grantor(&operation),
        KeyGrantor {
            account_id: AccountId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 7,
            manifest_id: ManifestId::from_bytes([9; 32]),
        }
    );
    assert_eq!(
        room_scoped_writer_action_kind(&operation).unwrap(),
        RoomScopedWriterActionKind::KEYS_SEALED_V2
    );

    let message = envelope(
        encode_canonical_body(&action).unwrap(),
        writer_scope(),
        3,
        6,
        7,
        RoomOperationKind::MESSAGE,
    );
    assert!(matches!(
        decode_room_scoped_writer_keys_sealed_v2(&message),
        Err(RoomScopedWriterShapeError::WrongOperationKind)
    ));
}
