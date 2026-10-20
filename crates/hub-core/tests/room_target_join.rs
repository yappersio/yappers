#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId},
    limits::{ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES, ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES},
    room_target_join::{
        RoomTargetJoinRequestError, RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest,
        derive_room_target_join_request_digest,
    },
    wire::{Ed25519Signature, WireVersion},
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/room-target-join-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap())
        .collect()
}

fn request() -> RoomTargetJoinRequestUnsigned {
    RoomTargetJoinRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        invite_operation_id: RoomOperationId::from_bytes([2; 32]),
        requester_account_id: AccountId::from_bytes([3; 32]),
        requester_device_id: DeviceId::from_bytes([5; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([4; 32]),
        request_nonce: [6; 32],
        requested_at_ms: 1000,
    }
}

#[test]
fn target_join_request_matches_independent_vectors_and_exact_bounds() {
    for (name, generation, requested_at_ms) in [("basic", 1, 1000), ("maximum", u32::MAX, u64::MAX)]
    {
        let body = RoomTargetJoinRequestUnsigned {
            requester_device_generation: generation,
            requested_at_ms,
            ..request()
        };
        let encoded = encode_canonical_body(&body).unwrap();
        assert_eq!(encoded, vector(&format!("{name}.unsigned")));
        assert_eq!(
            decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&encoded).unwrap(),
            body
        );
        assert_eq!(
            derive_room_target_join_request_digest(&body)
                .unwrap()
                .as_bytes()
                .as_slice(),
            vector(&format!("{name}.digest"))
        );
        assert_eq!(
            signature_preimage(SignatureDomain::RoomTargetJoinRequest, &encoded).unwrap(),
            vector(&format!("{name}.transcript"))
        );
        let signed = SignedRoomTargetJoinRequest {
            version: WireVersion::new(),
            unsigned: body,
            device_signature: Ed25519Signature::from_bytes(
                vector(&format!("{name}.signature")).try_into().unwrap(),
            ),
        };
        let signed_bytes = encode_canonical_body(&signed).unwrap();
        assert_eq!(signed_bytes, vector(&format!("{name}.signed")));
        assert_eq!(
            decode_canonical_body::<SignedRoomTargetJoinRequest>(&signed_bytes).unwrap(),
            signed
        );
        if name == "maximum" {
            assert_eq!(
                encoded.len(),
                ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
            );
            assert_eq!(
                signed_bytes.len(),
                ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
            );
        }
    }
}

#[test]
fn target_join_request_digest_binds_every_request_selector() {
    let original = derive_room_target_join_request_digest(&request()).unwrap();
    for field in 0..8 {
        let mut changed = request();
        match field {
            0 => changed.room_id = RoomId::from_bytes([7; 32]),
            1 => changed.invite_operation_id = RoomOperationId::from_bytes([7; 32]),
            2 => changed.requester_account_id = AccountId::from_bytes([7; 32]),
            3 => changed.requester_device_id = DeviceId::from_bytes([7; 32]),
            4 => changed.requester_device_generation += 1,
            5 => changed.requester_manifest_id = ManifestId::from_bytes([7; 32]),
            6 => changed.request_nonce = [7; 32],
            7 => changed.requested_at_ms += 1,
            _ => unreachable!(),
        }
        assert_ne!(
            derive_room_target_join_request_digest(&changed).unwrap(),
            original
        );
    }
}

#[test]
fn target_join_signed_wrapper_rejects_noncanonical_versions_and_lengths() {
    let signed = vector("basic.signed");
    for offset in [0, 1] {
        let mut invalid = signed.clone();
        invalid[offset] = 2;
        assert!(decode_canonical_body::<SignedRoomTargetJoinRequest>(&invalid).is_err());
    }
    let mut overlong = signed.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(decode_canonical_body::<SignedRoomTargetJoinRequest>(&overlong).is_err());
    let mut trailing = signed.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<SignedRoomTargetJoinRequest>(&trailing).is_err());
    assert!(
        decode_canonical_body::<SignedRoomTargetJoinRequest>(&signed[..signed.len() - 1]).is_err()
    );
    assert!(
        decode_canonical_body::<SignedRoomTargetJoinRequest>(&vec![
            0;
            ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
                + 1
        ])
        .is_err()
    );
    let body = vector("basic.unsigned");
    let transcript = signature_preimage(SignatureDomain::RoomTargetJoinRequest, &body).unwrap();
    for other in [
        SignatureDomain::RoomJoinLinkRequest,
        SignatureDomain::RoomJoinLinkPossession,
        SignatureDomain::RoomScopedOperation,
    ] {
        assert_ne!(transcript, signature_preimage(other, &body).unwrap());
    }
}

#[test]
fn target_join_request_rejects_zero_and_noncanonical_context() {
    let encoded = encode_canonical_body(&request()).unwrap();
    for range in [1..33, 33..65, 65..97, 97..129, 130..162, 162..194] {
        let mut invalid = encoded.clone();
        invalid[range].fill(0);
        assert!(decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&invalid).is_err());
    }
    for (offset, byte) in [(0, 0), (0, 2), (129, 0)] {
        let mut invalid = encoded.clone();
        invalid[offset] = byte;
        assert!(decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&invalid).is_err());
    }
    let mut overlong = encoded.clone();
    overlong[0] = 0x81;
    overlong.insert(1, 0);
    assert!(decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&overlong).is_err());
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&trailing).is_err());
    assert!(
        decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&encoded[..encoded.len() - 1])
            .is_err()
    );
    assert!(
        decode_canonical_body::<RoomTargetJoinRequestUnsigned>(&vec![
            0;
            ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
                + 1
        ])
        .is_err()
    );
}

#[test]
fn target_join_request_intake_skew_is_symmetric_bounded_and_not_authority() {
    let body = RoomTargetJoinRequestUnsigned {
        requested_at_ms: 500_000,
        ..request()
    };
    for now in [380_000, 500_000, 620_000] {
        body.validate_intake_time(now).unwrap();
    }
    for now in [379_999, 620_001, 0, u64::MAX] {
        assert_eq!(
            body.validate_intake_time(now),
            Err(RoomTargetJoinRequestError::ClockSkew)
        );
    }
    let near_zero = RoomTargetJoinRequestUnsigned {
        requested_at_ms: 0,
        ..body.clone()
    };
    near_zero.validate_intake_time(120_000).unwrap();
    let near_max = RoomTargetJoinRequestUnsigned {
        requested_at_ms: u64::MAX,
        ..body.clone()
    };
    near_max.validate_intake_time(u64::MAX - 120_000).unwrap();
    assert_eq!(
        near_max.validate_intake_time(u64::MAX - 120_001),
        Err(RoomTargetJoinRequestError::ClockSkew)
    );
    let invalid = RoomTargetJoinRequestUnsigned {
        requester_device_generation: 0,
        ..body.clone()
    };
    assert_eq!(
        invalid.validate_intake_time(0),
        Err(RoomTargetJoinRequestError::InvalidGeneration)
    );
    // Passing this clock predicate deliberately supplies no device signature or invite proof.
}
