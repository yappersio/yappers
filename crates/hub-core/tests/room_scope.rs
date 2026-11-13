use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPE_BODY_BYTES, ROOM_SCOPE_GENERATION_BODY_BYTES, ROOM_SCOPED_WRITER_LANE_BODY_BYTES,
    },
    room_scope::*,
    wire::WireVersion,
};

fn scope(kind: RoomScopeKind) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: matches!(
            kind,
            RoomScopeKind::CHANNEL_AUTHORITY | RoomScopeKind::WRITER_LANE
        )
        .then_some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: matches!(
            kind,
            RoomScopeKind::ACCOUNT_CATALOG | RoomScopeKind::WRITER_LANE
        )
        .then_some(AccountId::from_bytes([3; 32])),
        authority_grant_id: (kind == RoomScopeKind::WRITER_LANE)
            .then_some(RoomOperationId::from_bytes([4; 32])),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn scope_bytes_and_hashes_match_fixed_vectors() {
    // Preimages assembled separately; hashes cross-checked with blake3-py 1.0.9.
    let vectors = [
        (
            RoomScopeKind::SPACE_GOVERNANCE,
            "01010101010101010101010101010101010101010101010101010101010101010101000000",
            "4b2df8dbefdb7a7e309cb1bc0b2c5d414480d20609b885e81d1ab6f5c03af3fd",
        ),
        (
            RoomScopeKind::CHANNEL_AUTHORITY,
            "010201010101010101010101010101010101010101010101010101010101010101010102020202020202020202020202020202020202020202020202020202020202020000",
            "5d6104e514135619638ea549ec82fc3933d4b133cfbd9c236bdaab8d962f0004",
        ),
        (
            RoomScopeKind::ADMIN_CONTROL,
            "01030101010101010101010101010101010101010101010101010101010101010101000000",
            "db535a05ea9b95a273503932189eec7a4115b19b3194c6a7e9dc6b8ff62d5ef9",
        ),
        (
            RoomScopeKind::ACCOUNT_CATALOG,
            "010401010101010101010101010101010101010101010101010101010101010101010001030303030303030303030303030303030303030303030303030303030303030300",
            "660742e6e25afa5fd905111891c9c403d80a394aa7730d51542118a92275b878",
        ),
        (
            RoomScopeKind::WRITER_LANE,
            "01050101010101010101010101010101010101010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202010303030303030303030303030303030303030303030303030303030303030303010404040404040404040404040404040404040404040404040404040404040404",
            "bbec41463e0168dcbffc3bac476bc523710b28df99511ed726f39f8dcca9088b",
        ),
    ];
    for (kind, bytes_hex, id_hex) in vectors {
        let body = scope(kind);
        let encoded = encode_canonical_body(&body).unwrap();
        assert_eq!(hex(&encoded), bytes_hex);
        assert_eq!(hex(derive_room_scope_id(&body).unwrap().as_bytes()), id_hex);
        assert_eq!(
            decode_canonical_body::<RoomScopeIdBody>(&encoded).unwrap(),
            body
        );
    }
}

#[test]
fn generation_and_device_lane_match_fixed_vectors() {
    let writer = scope(RoomScopeKind::WRITER_LANE);
    let generation = RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id: derive_room_scope_id(&writer).unwrap(),
        frontier_commitment: [9; 32],
    };
    let encoded = encode_canonical_body(&generation).unwrap();
    assert_eq!(
        hex(&encoded),
        "01bbec41463e0168dcbffc3bac476bc523710b28df99511ed726f39f8dcca9088b0909090909090909090909090909090909090909090909090909090909090909"
    );
    assert_eq!(
        hex(derive_room_scope_generation_id(&generation)
            .unwrap()
            .as_bytes()),
        "dfbc54d87e951a5394a59b9806922cdbae7f5806c602791ba414b9d08a2953e1"
    );
    assert_eq!(
        decode_canonical_body::<RoomScopeGenerationIdBody>(&encoded).unwrap(),
        generation
    );
    let lane = RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: writer,
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 7,
    };
    let encoded = encode_canonical_body(&lane).unwrap();
    assert_eq!(
        hex(&encoded),
        "0101050101010101010101010101010101010101010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202010303030303030303030303030303030303030303030303030303030303030303010404040404040404040404040404040404040404040404040404040404040404050505050505050505050505050505050505050505050505050505050505050507"
    );
    assert_eq!(
        hex(derive_room_scoped_writer_lane_id(&lane).unwrap().as_bytes()),
        "e5569924964b3cb501eb0e4ce1eebde6dd4ab6cde449e23b323e99c7eda5d1d8"
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedWriterLaneIdBody>(&encoded).unwrap(),
        lane
    );
}

#[test]
fn writer_lane_binds_room_channel_account_grant_device_and_generation() {
    let base = RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: scope(RoomScopeKind::WRITER_LANE),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 7,
    };
    let mut changed = [base; 6];
    changed[0].scope.room_id = RoomId::from_bytes([2; 32]);
    changed[1].scope.channel_id = Some(RoomChannelId::from_bytes([3; 32]));
    changed[2].scope.subject_account_id = Some(AccountId::from_bytes([4; 32]));
    changed[3].scope.authority_grant_id = Some(RoomOperationId::from_bytes([5; 32]));
    changed[4].device_id = DeviceId::from_bytes([6; 32]);
    changed[5].device_generation = 8;
    let mut ids = std::collections::BTreeSet::new();
    ids.insert(derive_room_scoped_writer_lane_id(&base).unwrap());
    for body in changed {
        assert!(ids.insert(derive_room_scoped_writer_lane_id(&body).unwrap()));
    }
    let first = RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id: derive_room_scope_id(&base.scope).unwrap(),
        frontier_commitment: [9; 32],
    };
    let mut second = first;
    second.scope_id = derive_room_scope_id(&changed[1].scope).unwrap();
    assert_ne!(
        derive_room_scope_generation_id(&first).unwrap(),
        derive_room_scope_generation_id(&second).unwrap()
    );
    second = first;
    second.frontier_commitment = [10; 32];
    assert_ne!(
        derive_room_scope_generation_id(&first).unwrap(),
        derive_room_scope_generation_id(&second).unwrap()
    );
}

#[test]
fn public_scope_rejects_private_selectors_and_writer_requires_incarnation() {
    for kind in [
        RoomScopeKind::SPACE_GOVERNANCE,
        RoomScopeKind::ADMIN_CONTROL,
    ] {
        let mut invalid = [scope(kind); 3];
        invalid[0].channel_id = Some(RoomChannelId::from_bytes([2; 32]));
        invalid[1].subject_account_id = Some(AccountId::from_bytes([3; 32]));
        invalid[2].authority_grant_id = Some(RoomOperationId::from_bytes([4; 32]));
        for body in invalid {
            assert!(encode_canonical_body(&body).is_err());
            let bytes = postcard::to_allocvec(&body).unwrap();
            assert!(decode_canonical_body::<RoomScopeIdBody>(&bytes).is_err());
        }
    }
    let mut writer = scope(RoomScopeKind::WRITER_LANE);
    writer.authority_grant_id = None;
    assert!(derive_room_scope_id(&writer).is_err());
    let mut lane = RoomScopedWriterLaneIdBody {
        version: WireVersion::new(),
        scope: scope(RoomScopeKind::CHANNEL_AUTHORITY),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 7,
    };
    assert!(derive_room_scoped_writer_lane_id(&lane).is_err());
    lane.scope = scope(RoomScopeKind::WRITER_LANE);
    lane.device_generation = 0;
    assert!(derive_room_scoped_writer_lane_id(&lane).is_err());
    lane.device_generation = 7;
    lane.device_id = DeviceId::from_bytes([0; 32]);
    assert!(derive_room_scoped_writer_lane_id(&lane).is_err());
    let mut generation = RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id: RoomScopeId::from_bytes([0; 32]),
        frontier_commitment: [9; 32],
    };
    assert!(derive_room_scope_generation_id(&generation).is_err());
    generation.scope_id = RoomScopeId::from_bytes([1; 32]);
    generation.frontier_commitment = [0; 32];
    assert!(derive_room_scope_generation_id(&generation).is_err());
}

#[test]
fn scope_decoder_rejects_unknown_noncanonical_and_oversized_bodies() {
    let body = scope(RoomScopeKind::SPACE_GOVERNANCE);
    let encoded = encode_canonical_body(&body).unwrap();
    let mut future = encoded.clone();
    future[0] = 2;
    assert!(decode_canonical_body::<RoomScopeIdBody>(&future).is_err());
    // P-FORWARD-COMPAT D3: a kind this build does not know is unknown, never malformed.
    future = encoded.clone();
    future[1] = 6;
    assert!(matches!(
        decode_canonical_body::<RoomScopeIdBody>(&future),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(6)))
    ));
    future = encoded.clone();
    future.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopeIdBody>(&future),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    let mut overlong = vec![0x81, 0];
    overlong.extend_from_slice(&encoded[1..]);
    assert!(matches!(
        decode_canonical_body::<RoomScopeIdBody>(&overlong),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<RoomScopeIdBody>(&[0; ROOM_SCOPE_BODY_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let generation_oversize = vec![0; ROOM_SCOPE_GENERATION_BODY_BYTES + 1];
    assert!(matches!(
        decode_canonical_body::<RoomScopeGenerationIdBody>(&generation_oversize),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let lane_oversize = vec![0; ROOM_SCOPED_WRITER_LANE_BODY_BYTES + 1];
    assert!(matches!(
        decode_canonical_body::<RoomScopedWriterLaneIdBody>(&lane_oversize),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(!RoomScopeKind::from_code(0).unwrap().is_known());
    assert!(!RoomScopeKind::from_code(6).unwrap().is_known());
    for field in 0..4 {
        let mut writer = scope(RoomScopeKind::WRITER_LANE);
        match field {
            0 => writer.room_id = RoomId::from_bytes([0; 32]),
            1 => writer.channel_id = Some(RoomChannelId::from_bytes([0; 32])),
            2 => writer.subject_account_id = Some(AccountId::from_bytes([0; 32])),
            _ => writer.authority_grant_id = Some(RoomOperationId::from_bytes([0; 32])),
        }
        assert!(encode_canonical_body(&writer).is_err());
    }
}
