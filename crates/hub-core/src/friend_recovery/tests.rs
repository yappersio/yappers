//! Independent frame boundaries, open dispatch and no-positive future outcomes.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::codec::{
    CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body,
    encode_wire_frame,
};

fn frame(kind: u16, payload: Vec<u8>) -> FriendRecoveryFrame {
    FriendRecoveryFrame {
        kind: FriendRecoveryKind::from_code(kind).unwrap(),
        request_id: [9; 16],
        payload: BoundedBytes::new(payload).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn all_assigned_kinds_match_portable_frame_vectors_and_exact_current_header() {
    let source = include_str!("../../../../testdata/wire-protocol/friend-recovery-vectors.txt");
    for (name, kind) in [
        ("read", FriendRecoveryKind::READ),
        ("snapshot", FriendRecoveryKind::SNAPSHOT),
        ("page", FriendRecoveryKind::PAGE),
        ("outcome", FriendRecoveryKind::OUTCOME),
    ] {
        let prefix = format!("{name}-frame=");
        let hex = source
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let read = FriendRecoveryFrame::decode_with_payload_status(&bytes).unwrap();
        assert_eq!(read.frame.kind, kind);
        assert!(matches!(read.payload, PayloadStatus::Known));
        assert_eq!(encode_canonical_body(&read.frame).unwrap(), bytes);
        if name != "read" {
            let prefix = format!("{name}-wire=");
            let hex = source
                .lines()
                .find_map(|line| line.strip_prefix(&prefix))
                .unwrap();
            let wire = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(encode_wire_frame(&read.frame).unwrap(), wire);
            assert!(matches!(
                FriendRecoveryFrame::decode_wire_with_payload_status(&wire)
                    .unwrap()
                    .payload,
                PayloadStatus::Known
            ));
        }
    }
}
#[test]
fn exact_maximum_frame_and_each_registered_child_ceiling_are_enforced() {
    assert_eq!(FriendRecoveryFrame::STRUCTURAL_MAX_BYTES, 262_086);
    assert_eq!(FriendRecoveryOutcome::STRUCTURAL_MAX_BYTES, 38);
    let mut value = frame(u16::MAX, vec![7; RECOVERY_READ_PAGE_BYTES]);
    value.ext = postcard::from_bytes(&[vec![63, 2, 61], vec![8; 61]].concat()).unwrap();
    let bytes = encode_canonical_body(&value).unwrap();
    assert_eq!(bytes.len(), FriendRecoveryFrame::MAX_BODY_BYTES);
    assert_eq!(encode_wire_frame(&value).unwrap().len(), 262_102);
    let restored: FriendRecoveryFrame = decode_canonical_body(&bytes).unwrap();
    assert!(restored == value);
    let mut over = bytes;
    over.push(0);
    assert!(decode_canonical_body::<FriendRecoveryFrame>(&over).is_err());
    for kind in [
        FriendRecoveryKind::READ,
        FriendRecoveryKind::SNAPSHOT,
        FriendRecoveryKind::PAGE,
        FriendRecoveryKind::OUTCOME,
    ] {
        let maximum = kind.payload_limit().unwrap();
        if maximum < RECOVERY_READ_PAGE_BYTES {
            assert!(encode_canonical_body(&frame(kind.code(), vec![0; maximum + 1])).is_err());
        } else {
            assert!(BoundedBytes::<RECOVERY_READ_PAGE_BYTES>::new(vec![0; maximum + 1]).is_err());
        }
    }
    assert!(encode_canonical_body(&frame(0, vec![])).is_err());
    let mut zero = frame(1, vec![]);
    zero.request_id = [0; 16];
    assert!(encode_canonical_body(&zero).is_err());
}

#[test]
fn unknown_requests_preserve_routing_and_only_requests_receive_unsupported() {
    for kind in [2, 127] {
        let input = frame(kind, vec![17]);
        let bytes = encode_canonical_body(&input).unwrap();
        let read = FriendRecoveryFrame::decode_with_payload_status(&bytes).unwrap();
        assert!(
            matches!(read.payload, PayloadStatus::Unknown(UnknownPart::Kind(code)) if code == kind)
        );
        let reply = read.unsupported_reply().unwrap().unwrap();
        assert_eq!(reply.request_id, input.request_id);
        assert_eq!(reply.kind, FriendRecoveryKind::OUTCOME);
        let outcome: FriendRecoveryOutcome =
            decode_canonical_body(reply.payload.as_slice()).unwrap();
        assert_eq!(outcome.code, FriendRecoveryOutcomeCode::UNSUPPORTED);
        assert_eq!(outcome.unsupported_kind.code(), kind);
    }
    for kind in [128, 131, 255, u16::MAX] {
        let read = FriendRecoveryFrame::decode_with_payload_status(
            &encode_canonical_body(&frame(kind, vec![])).unwrap(),
        )
        .unwrap();
        assert!(read.unsupported_reply().unwrap().is_none());
    }
}

#[test]
fn even_frame_fields_roundtrip_and_critical_fields_remain_unknown() {
    let input = frame(2, vec![8]);
    let core = encode_canonical_body(&input).unwrap();
    for number in [2, 3] {
        let bytes = [core.as_slice(), &[3, number, 1, 99]].concat();
        let read = FriendRecoveryFrame::decode_with_payload_status(&bytes).unwrap();
        assert_eq!(encode_canonical_body(&read.frame).unwrap(), bytes);
        if number == 2 {
            assert!(matches!(
                read.payload,
                PayloadStatus::Unknown(UnknownPart::Kind(2))
            ));
        } else {
            assert!(matches!(
                read.payload,
                PayloadStatus::Unknown(UnknownPart::CriticalField(3))
            ));
        }
    }
    let malformed = frame(1, vec![1]);
    let read = FriendRecoveryFrame::decode_with_payload_status(
        &encode_canonical_body(&malformed).unwrap(),
    )
    .unwrap();
    assert!(matches!(read.payload, PayloadStatus::Malformed(_)));
    assert!(read.unsupported_reply().unwrap().is_none());
}

#[test]
fn every_outcome_and_future_code_has_exact_empty_region_bytes() {
    for code in [1, 2, 3, 4, 99] {
        let value = FriendRecoveryOutcome {
            code: FriendRecoveryOutcomeCode::from_code(code).unwrap(),
            unsupported_kind: if code == 4 {
                FriendRecoveryKind::READ
            } else {
                FriendRecoveryKind::NONE
            },
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&value).unwrap();
        assert_eq!(bytes, [code as u8, u8::from(code == 4)]);
        assert!(decode_canonical_body::<FriendRecoveryOutcome>(&bytes).unwrap() == value);
        let nested = postcard::to_allocvec(&value).unwrap();
        assert_eq!(nested, [code as u8, u8::from(code == 4), 0]);
    }
    let invalid = FriendRecoveryOutcome {
        code: FriendRecoveryOutcomeCode::NONE,
        unsupported_kind: FriendRecoveryKind::NONE,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&invalid).is_err());
    let raw = [0, 0];
    assert!(!matches!(
        decode_canonical_body::<FriendRecoveryOutcome>(&raw),
        Err(CanonicalWireError::Unknown(_))
    ));
}

use crate::mailbox_request_fixture as request_fixture;

fn discovery_vector() -> Vec<u8> {
    use crate::{
        codec::CanonicalBytes,
        ids::{AccountId, ManifestId},
        mailbox::request::FriendDiscovery,
    };
    let source = include_str!("../../../../testdata/wire-protocol/friend-recovery-vectors.txt");
    let hex = source
        .lines()
        .find_map(|line| line.strip_prefix("snapshot-frame="))
        .unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let frame: FriendRecoveryFrame = decode_canonical_body(&bytes).unwrap();
    let mut snapshot: RecoveryReadSnapshot =
        decode_canonical_body(frame.payload.as_slice()).unwrap();
    let request = request_fixture::request(
        AccountId::from_bytes([41; 32]),
        AccountId::from_bytes([42; 32]),
        ManifestId::from_bytes([43; 32]),
    );
    snapshot.ext.friend_discovery = Some(
        CanonicalBytes::from_value(&FriendDiscovery {
            account_id: request.sender,
            name: request.name,
            bootstrap: request.sender_bootstrap,
            authority: request.authority,
            ext: Default::default(),
        })
        .unwrap(),
    );
    snapshot.ext.unknown.push(4, vec![7, 8]);
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<RecoveryReadSnapshot>(&bytes).unwrap(),
        snapshot
    );
    bytes
}

fn discovery_request_vector() -> Vec<u8> {
    let source = include_str!("../../../../testdata/wire-protocol/friend-recovery-vectors.txt");
    let hex = source
        .lines()
        .find_map(|line| line.strip_prefix("read-unsigned="))
        .unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut request: RecoveryReadUnsigned = decode_canonical_body(&bytes).unwrap();
    request.ext.friend_discovery = Some(true);
    let bytes = encode_canonical_body(&request).unwrap();
    assert_eq!(
        decode_canonical_body::<RecoveryReadUnsigned>(&bytes).unwrap(),
        request
    );
    bytes
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for byte in bytes {
        write!(text, "{byte:02x}").unwrap();
    }
    text.push('\n');
    text
}

#[test]
fn recovery_discovery_uses_the_optional_region_and_round_trips_unknown_fields() {
    assert_eq!(
        hex(&discovery_request_vector()),
        include_str!("../../../../testdata/wire-v1/friend-recovery-discovery-request.hex")
    );
    assert_eq!(
        hex(&discovery_vector()),
        include_str!("../../../../testdata/wire-v1/friend-recovery-discovery.hex")
    );
}

#[test]
#[ignore = "manual recovery discovery vector regeneration"]
fn print_recovery_discovery_vector() {
    let path = std::path::PathBuf::from(std::env::var_os("HUB_GOLDEN_OUTPUT").unwrap());
    std::fs::write(&path, hex(&discovery_vector())).unwrap();
    std::fs::write(
        path.with_file_name("friend-recovery-discovery-request.hex"),
        hex(&discovery_request_vector()),
    )
    .unwrap();
}
