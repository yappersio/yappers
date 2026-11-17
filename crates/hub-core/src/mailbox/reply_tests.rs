//! Complete reply vectors exercise canonical dispatch for every operation code.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::dispatch::validate_payload;
use super::error::ErrorCode;
use super::error::ErrorReply;
use super::error::UNSUPPORTED;
use super::ids::CopyId;
use super::ids::GrantId;
use super::ids::StoreId;
use super::inbox::GrantResult;
use super::inbox::GrantResultState;
use super::inbox::PendingEntry;
use super::ops::FrameKind;
use super::replies::*;
use super::service::Descriptor;
use super::service::StoreIntroduction;
use super::work::WorkOffer;
use super::work::WorkPurpose;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body, encode_canonical_body_preserving_unknown,
    },
    wire::Ed25519Signature,
};

fn ext() -> OpaqueExtensions {
    OpaqueExtensions::empty()
}
fn signature() -> Ed25519Signature {
    Ed25519Signature::from_bytes([9; 64])
}

fn check<T: CanonicalBody>(kind: FrameKind, value: &T) {
    let bytes = encode_canonical_body(value).unwrap();
    assert!(bytes.len() <= T::MAX_BODY_BYTES);
    assert!(validate_payload(kind, &bytes).is_ok());
    let decoded: T = decode_canonical_body(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}

#[test]
fn all_nineteen_reply_payloads_and_error_round_trip_through_dispatch() {
    let plan = CanonicalBytes::from_value(&super::control_tests::plan()).unwrap();
    let descriptor = Descriptor {
        store_id: StoreId::from_bytes([1; 16]),
        endpoint: [2; 32],
        service_key: [3; 32],
        region: BoundedBytes::new(b"eu-1".to_vec()).unwrap(),
        relays: BoundedVec::new(vec![]).unwrap(),
        issued_at: 1,
        expires_at: 86_400_001,
        optional_flags: 0,
        plan: plan.clone(),
        signature: signature(),
        ext: ext(),
    };
    let introduction = StoreIntroduction {
        store_id: descriptor.store_id,
        endpoint: descriptor.endpoint,
        service_key: descriptor.service_key,
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: descriptor.expires_at,
        signature: signature(),
        ext: ext(),
    };
    check(
        FrameKind::DESCRIBE_REPLY,
        &DescribeReply {
            descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
            introduction: CanonicalBytes::from_value(&introduction).unwrap(),
            server_time_ms: None,
            certificate: None,
            ext: ext(),
        },
    );
    check(
        FrameKind::AUTH_REPLY,
        &AuthReply {
            incarnation: [1; 16],
            grant_digest: [2; 32],
            roster_hash: [3; 32],
            control_revision: 1,
            plan,
            state: AuthState::READY,
            server_time_ms: Some(1),
            ext: ext(),
        },
    );
    let control = ControlReply {
        control_revision: 1,
        incarnation: [1; 16],
        state: ControlState::REPLAY,
        ext: ext(),
    };
    for kind in [
        FrameKind::ALLOCATE_REPLY,
        FrameKind::SLOT_SET_REPLY,
        FrameKind::RESET_REPLY,
        FrameKind::PLAN_SET_REPLY,
    ] {
        check(kind, &control);
    }
    check(
        FrameKind::GRANT_BATCH_REPLY,
        &GrantBatchReply {
            digest: [1; 32],
            results: BoundedVec::new(vec![
                CanonicalBytes::from_value(&GrantResult {
                    id: GrantId::from_bytes([2; 16]),
                    revision: 1,
                    state: GrantResultState::APPLIED,
                    ext: ext(),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: ext(),
        },
    );
    check(
        FrameKind::RECORD_PUT_REPLY,
        &RecordPutReply {
            record_id: [6; 32],
            complete: true,
            ext: ext(),
        },
    );
    check(
        FrameKind::RECORD_GET_REPLY,
        &RecordGetReply {
            head: CanonicalBytes::from_value(&super::operation_tests::head()).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(vec![1; 10]).unwrap(),
            ext: ext(),
        },
    );
    check(
        FrameKind::PUT_REPLY,
        &PutReply {
            state: PutState::COMMITTED,
            ext: ext(),
        },
    );
    check(
        FrameKind::STATUS_REPLY,
        &StatusReply {
            states: BoundedVec::new(vec![StatusState::COMMITTED, StatusState::GONE]).unwrap(),
            ext: ext(),
        },
    );
    let copy = super::operation_tests::copy(1);
    check(
        FrameKind::PENDING_REPLY,
        &PendingReply {
            items: BoundedVec::new(vec![
                CanonicalBytes::from_value(&PendingEntry {
                    seq: 1,
                    header: copy.header.clone(),
                    ext: ext(),
                })
                .unwrap(),
            ])
            .unwrap(),
            next_after: 1,
            more: false,
            ext: ext(),
        },
    );
    check(
        FrameKind::GET_REPLY,
        &GetReply {
            index: 0,
            last: true,
            state: GetState::BODY,
            id: CopyId::from_bytes([1; 32]),
            copy: Some(CanonicalBytes::from_value(&copy).unwrap()),
            ext: ext(),
        },
    );
    check(
        FrameKind::ACK_REPLY,
        &AckReply {
            processed: 1,
            ext: ext(),
        },
    );
    for kind in [
        FrameKind::PUSH_SET_REPLY,
        FrameKind::SIBLING_WAKE_REPLY,
        FrameKind::SPACE_WAKE_REPLY,
    ] {
        check(
            kind,
            &PushWakeReply {
                state: PushState::ACCEPTED,
                ext: ext(),
            },
        );
    }
    check(
        FrameKind::WORK_CHALLENGE_REPLY,
        &WorkChallengeReply {
            offer: CanonicalBytes::from_value(&WorkOffer {
                purpose: WorkPurpose::SIGNUP,
                entry_id: [0; 16],
                subject: [1; 32],
                body_hash: [2; 32],
                writer_endpoint: [3; 32],
                expires_at: 120_000,
                bits: 0,
                nonce: [4; 16],
                signature: signature(),
                ext: ext(),
            })
            .unwrap(),
            ext: ext(),
        },
    );
    check(
        FrameKind::REQUEST_PUT_REPLY,
        &PutReply {
            state: PutState::COMMITTED,
            ext: ext(),
        },
    );
    check(
        FrameKind::ERROR,
        &ErrorReply {
            code: UNSUPPORTED,
            retry_after_ms: 0,
            current_revision: 0,
            unsupported_kind: FrameKind::from_code(0x1234).unwrap(),
            ext: ext(),
        },
    );
}

#[test]
fn an_unknown_pending_entry_keeps_its_page_known_but_a_malformed_entry_does_not() {
    let copy = super::operation_tests::copy(1);
    let mut entry = PendingEntry {
        seq: 1,
        header: copy.header.clone(),
        ext: ext(),
    };
    entry.ext.unknown.push(3, vec![9]);
    let entry = CanonicalBytes::from_bytes_preserving_unknown(
        encode_canonical_body_preserving_unknown(&entry).unwrap(),
    )
    .unwrap();
    assert_eq!(
        PendingEntry::inspect(&entry).unwrap(),
        (
            1,
            CopyId::from_bytes([1; 32]),
            Some(UnknownPart::CriticalField(3))
        )
    );
    let mut bytes = encode_canonical_body(&PendingReply {
        items: BoundedVec::new(vec![entry]).unwrap(),
        next_after: 1,
        more: false,
        ext: ext(),
    })
    .unwrap();
    assert!(validate_payload(FrameKind::PENDING_REPLY, &bytes).is_ok());
    // The entry's region claims two value bytes but holds one: truncation, not unknown.
    let at = bytes.len() - 6;
    assert_eq!(bytes[at..at + 4], [3, 3, 1, 9]);
    bytes[at + 2] = 2;
    assert!(matches!(
        validate_payload(FrameKind::PENDING_REPLY, &bytes),
        Err(error) if !matches!(error, CanonicalWireError::Unknown(_))
    ));
}

#[test]
fn an_unknown_error_code_with_a_retry_hint_is_a_refusal_and_without_one_stays_unknown() {
    let future = ErrorCode::from_code(99).unwrap();
    let reply = |retry_after_ms| ErrorReply {
        code: future,
        retry_after_ms,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: ext(),
    };
    let bytes = encode_canonical_body(&reply(5000)).unwrap();
    assert!(validate_payload(FrameKind::ERROR, &bytes).is_ok());
    let decoded: ErrorReply = decode_canonical_body(&bytes).unwrap();
    assert_eq!((decoded.code, decoded.retry_after_ms), (future, 5000));
    let bytes = encode_canonical_body_preserving_unknown(&reply(0)).unwrap();
    assert!(matches!(
        validate_payload(FrameKind::ERROR, &bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
}
