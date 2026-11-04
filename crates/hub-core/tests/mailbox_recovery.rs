//! Retained friend-read bodies keep exact pre-carrier bytes and nested region rules.
#[path = "support/region_growth.rs"]
mod region_growth;
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body},
    friend_recovery::{
        FriendRecoveryFrame, FriendRecoveryKind, FriendRecoveryOutcome, FriendRecoveryOutcomeCode,
        RecoveryReadRequest, RecoveryReadUnsigned,
    },
    ids::{AccountId, IrohEndpointId},
    wire::WireVersion,
};
use region_growth::encode_canonical_body;

fn golden(name: &str) -> Vec<u8> {
    let prefix = format!("{name}=");
    let hex = include_str!("../../../testdata/wire-protocol/mailbox-recovery-vectors.txt")
        .lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn recovery_unsigned_binding_has_exact_wire_bytes_and_rejects_unsafe_cursor() {
    let value = RecoveryReadUnsigned {
        version: WireVersion::new(),
        request_id: [1; 16],
        account_id: AccountId::from_bytes([2; 32]),
        service_endpoint_id: IrohEndpointId::from_bytes([3; 32]),
        claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        nonce: [5; 32],
        expected: None,
        after: None,
        limit: 1,
        ext: Default::default(),
    };
    let bytes = golden("read-unsigned");
    assert_eq!(encode_canonical_body(&value).unwrap(), bytes);
    assert_eq!(
        decode_canonical_body::<RecoveryReadUnsigned>(&bytes).unwrap(),
        value
    );
    let signed = RecoveryReadRequest {
        version: WireVersion::new(),
        unsigned: value.clone(),
        root_signature: hub_core::wire::Ed25519Signature::from_bytes([7; 64]),
    };
    let bytes = encode_canonical_body(&signed).unwrap();
    assert_eq!(bytes, golden("read-signed"));
    let frame = FriendRecoveryFrame {
        kind: FriendRecoveryKind::READ,
        request_id: value.request_id,
        payload: hub_core::bounded::BoundedBytes::new(bytes.clone()).unwrap(),
        ext: Default::default(),
    };
    let actual = encode_canonical_body(&frame).unwrap();
    // Independently framed: raw kind 1 + B16 + canonical length 214 + exact signed child.
    assert_eq!(
        actual,
        [vec![1], vec![1; 16], vec![0xd6, 1], bytes].concat()
    );
    assert_eq!(RecoveryReadUnsigned::MAX_BODY_BYTES, 4096);
    assert_eq!(RecoveryReadRequest::MAX_BODY_BYTES, 8192);
    let mut invalid = value.clone();
    invalid.after = Some(hub_core::ids::GovernanceOpId::from_bytes([1; 32]));
    assert!(encode_canonical_body(&invalid).is_err());
    invalid = value.clone();
    invalid.nonce = [0; 32];
    assert!(encode_canonical_body(&invalid).is_err());
    invalid = value;
    invalid.limit = 513;
    assert!(encode_canonical_body(&invalid).is_err());
    for (code, raw) in [
        (FriendRecoveryOutcomeCode::NOT_FOUND, 1),
        (FriendRecoveryOutcomeCode::RETRY_LATER, 2),
        (FriendRecoveryOutcomeCode::REJECTED, 3),
    ] {
        let body = FriendRecoveryOutcome {
            code,
            unsupported_kind: FriendRecoveryKind::NONE,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&body).unwrap();
        assert_eq!(bytes, [raw, 0]);
        assert!(decode_canonical_body::<FriendRecoveryOutcome>(&bytes).unwrap() == body);
    }
    let invalid = FriendRecoveryOutcome {
        code: FriendRecoveryOutcomeCode::NOT_FOUND,
        unsupported_kind: FriendRecoveryKind::READ,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&invalid).is_err());
}

#[test]
fn signed_read_preserves_nested_even_extensions_and_propagates_unknown_and_bounds() {
    use hub_core::{
        codec::{CanonicalWireError, UnknownPart},
        friend_recovery::RecoveryReadRequest,
        wire::Ed25519Signature,
    };
    let value = RecoveryReadUnsigned {
        version: WireVersion::new(),
        request_id: [1; 16],
        account_id: AccountId::from_bytes([2; 32]),
        service_endpoint_id: IrohEndpointId::from_bytes([3; 32]),
        claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        nonce: [5; 32],
        expected: None,
        after: None,
        limit: 1,
        ext: Default::default(),
    };
    let core = encode_canonical_body(&value).unwrap();
    fn raw_unsigned(core: &[u8], tail: &[u8]) -> RecoveryReadUnsigned {
        let mut bytes = core.to_vec();
        bytes.extend(tail);
        postcard::from_bytes(&bytes).unwrap()
    }
    let request = RecoveryReadRequest {
        version: WireVersion::new(),
        unsigned: raw_unsigned(&core, &[3, 4, 1, 0xaa]),
        root_signature: Ed25519Signature::from_bytes([9; 64]),
    };
    let bytes = encode_canonical_body(&request).unwrap();
    let restored = decode_canonical_body::<RecoveryReadRequest>(&bytes).unwrap();
    assert_eq!(
        restored.unsigned.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(4, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&restored).unwrap(), bytes);
    let critical = RecoveryReadRequest {
        unsigned: raw_unsigned(&core, &[3, 3, 1, 0xaa]),
        ..request.clone()
    };
    assert!(matches!(
        decode_canonical_body::<RecoveryReadRequest>(&postcard::to_allocvec(&critical).unwrap()),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    for (size, valid) in [(251, true), (252, false)] {
        let mut tail = vec![if size == 251 { 254 } else { 255 }, 1, 4, size as u8, 1];
        tail.extend(vec![0xaa; size]);
        let bounded = RecoveryReadRequest {
            unsigned: raw_unsigned(&core, &tail),
            ..request.clone()
        };
        let result =
            decode_canonical_body::<RecoveryReadRequest>(&postcard::to_allocvec(&bounded).unwrap());
        assert_eq!(
            result.is_ok(),
            valid,
            "nested extension limit at {size} value bytes"
        );
    }
}
