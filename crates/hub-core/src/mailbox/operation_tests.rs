//! All operation schemas cross the canonical boundary before transport wiring.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::copy::Copy;
use super::copy::CopyHeader;
use super::copy::SIZE_CLASSES;
use super::copy::SizeClass;
use super::copy::Wake;
use super::grants::Grant;
use super::grants::GrantKind;
use super::grants::GrantState;
use super::grants::GrantUpdate;
use super::ids::AllocationId;
use super::ids::CopyId;
use super::ids::GrantId;
use super::ids::SlotId;
use super::inbox;
use super::inbox::AckDisposition;
use super::inbox::AckEntry;
use super::ops::FrameKind;
use super::ops::MailboxFrame;
use super::ops::REPLY_MAXIMA;
use super::ops::REQUEST_MAXIMA;
use super::records::RecordHead;
use super::records::RecordKind;
use super::replies;
use super::requests::*;
use super::work::Admission;
use super::work::AdmissionKind;
use super::work::WorkPurpose;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    wire::Ed25519Signature,
};

fn ext() -> OpaqueExtensions {
    OpaqueExtensions::empty()
}
fn signature() -> Ed25519Signature {
    Ed25519Signature::from_bytes([9; 64])
}

pub(super) fn copy(class: u16) -> Copy {
    Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([1; 32]),
            grant_id: GrantId::from_bytes([2; 16]),
            epoch: 1,
            not_after: 123_456,
            wake: Wake::NONE,
            size_class: SizeClass::from_code(class).unwrap(),
            ext: ext(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; SIZE_CLASSES[class as usize]]).unwrap(),
        ext: ext(),
    }
}

pub(super) fn head() -> RecordHead {
    RecordHead {
        kind: RecordKind::ACCOUNT_AUTHORITY,
        revision: 1,
        record_id: [6; 32],
        page_count: 1,
        total_bytes: 10,
        digest: [7; 32],
        plaintext_hash: [8; 32],
        publisher_slot: SlotId::from_bytes([7; 16]),
        expected_current: None,
        signature: signature(),
        ext: ext(),
    }
}

fn check_request<T: CanonicalBody>(kind: FrameKind, value: &T) {
    assert_eq!(
        T::MAX_BODY_BYTES,
        REQUEST_MAXIMA[usize::from(kind.code() - 1)]
    );
    let payload = encode_canonical_body(value).unwrap();
    let decoded = decode_canonical_body::<T>(&payload).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), payload);
    let frame = MailboxFrame {
        kind,
        request_id: [1; 16],
        payload: BoundedBytes::new(payload).unwrap(),
        ext: ext(),
    };
    let encoded = encode_canonical_body(&frame).unwrap();
    assert!(decode_canonical_body::<MailboxFrame>(&encoded).is_ok());
}

#[test]
fn all_nineteen_request_payloads_round_trip_with_their_registered_bounds() {
    let roster = CanonicalBytes::from_value(&super::control_tests::roster()).unwrap();
    check_request(
        FrameKind::DESCRIBE,
        &Describe {
            signup: None,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::AUTH,
        &Auth {
            role: AuthRole::RECOVERY,
            allocation: AllocationId::from_bytes([2; 32]),
            slot: SlotId::from_bytes([0; 16]),
            activation: None,
            signature: signature(),
            ext: ext(),
        },
    );
    let control = ControlMutation {
        roster: roster.clone(),
        actor_slot: SlotId::from_bytes([7; 16]),
        activation: None,
        signature: signature(),
        ext: ext(),
    };
    check_request::<Allocate>(FrameKind::ALLOCATE, &control);
    check_request::<SlotSet>(FrameKind::SLOT_SET, &control);
    check_request(
        FrameKind::RESET,
        &Reset {
            roster: roster.clone(),
            expected_revision: 0,
            signature: signature(),
            ext: ext(),
        },
    );
    check_request(
        FrameKind::PLAN_SET,
        &PlanSet {
            roster,
            actor_slot: SlotId::from_bytes([7; 16]),
            signature: signature(),
            ext: ext(),
        },
    );
    let grant = Grant {
        id: GrantId::from_bytes([2; 16]),
        write_key: [3; 32],
        revision: 1,
        max_items: 10,
        max_bytes: 4096,
        message_wakes_per_hour: 3,
        call_wakes_per_hour: 4,
        state: GrantState::ACTIVE,
        ext: crate::mailbox::grants::GrantExtensions {
            unknown: ext().unknown,
            ..Default::default()
        },
    };
    let update = GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: super::allocation_binding::AllocationBindingExtensions {
            allocation_tag: Some([5; 32]),
            unknown: ext().unknown,
        },
    };
    check_request(
        FrameKind::GRANT_BATCH,
        &GrantBatch {
            grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()]).unwrap(),
            ext: ext(),
        },
    );
    check_request(
        FrameKind::RECORD_PUT,
        &RecordPut {
            head: CanonicalBytes::from_value(&head()).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(vec![1; 10]).unwrap(),
            retire_previous_day: 0,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::RECORD_GET,
        &RecordGet {
            kind: RecordKind::ACCOUNT_AUTHORITY,
            record_id: None,
            page_index: 0,
            read_proof: None,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::PUT,
        &Put {
            copy: CanonicalBytes::from_value(&copy(1)).unwrap(),
            signature: signature(),
            ext: ext(),
        },
    );
    let ids = BoundedVec::new(vec![CopyId::from_bytes([1; 32])]).unwrap();
    check_request(
        FrameKind::STATUS,
        &Status {
            grant_id: GrantId::from_bytes([2; 16]),
            ids: ids.clone(),
            signature: signature(),
            ext: ext(),
        },
    );
    check_request(
        FrameKind::PENDING,
        &inbox::Pending {
            after_seq: 0,
            limit: 64,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::GET,
        &inbox::Get {
            ids,
            byte_budget: 4096,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::ACK,
        &inbox::Ack {
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&AckEntry {
                    copy_id: CopyId::from_bytes([1; 32]),
                    disposition: AckDisposition::STORED,
                    ext: ext(),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: ext(),
        },
    );
    check_request(
        FrameKind::PUSH_SET,
        &PushSet {
            decision_version: 1,
            registration: None,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::SIBLING_WAKE,
        &SiblingWake {
            slots: BoundedVec::new(vec![SlotId::from_bytes([8; 16])]).unwrap(),
            wake: Wake::MESSAGE,
            ext: ext(),
        },
    );
    check_request(
        FrameKind::WORK_CHALLENGE,
        &WorkChallenge {
            purpose: WorkPurpose::SIGNUP,
            entry_id: [0; 16],
            subject: [2; 32],
            body_hash: [3; 32],
            ext: ext(),
        },
    );
    check_request(
        FrameKind::REQUEST_PUT,
        &RequestPut {
            copy: CanonicalBytes::from_value(&copy(1)).unwrap(),
            admission: CanonicalBytes::from_value(&Admission {
                kind: AdmissionKind::INVITATION,
                payload: BoundedBytes::new(vec![5; 32]).unwrap(),
                ext: ext(),
            })
            .unwrap(),
            ext: ext(),
        },
    );
    check_request(
        FrameKind::SPACE_WAKE,
        &SpaceWake {
            entries: BoundedVec::new(vec![(
                GrantId::from_bytes([9; 16]),
                SlotId::from_bytes([8; 16]),
            )])
            .unwrap(),
            ext: ext(),
        },
    );
}

#[test]
fn all_reply_schema_bounds_match_the_nineteen_operation_registry() {
    let maxima = [
        replies::DescribeReply::MAX_BODY_BYTES,
        replies::AuthReply::MAX_BODY_BYTES,
        replies::ControlReply::MAX_BODY_BYTES,
        replies::ControlReply::MAX_BODY_BYTES,
        replies::ControlReply::MAX_BODY_BYTES,
        replies::ControlReply::MAX_BODY_BYTES,
        replies::GrantBatchReply::MAX_BODY_BYTES,
        replies::RecordPutReply::MAX_BODY_BYTES,
        replies::RecordGetReply::MAX_BODY_BYTES,
        replies::PutReply::MAX_BODY_BYTES,
        replies::StatusReply::MAX_BODY_BYTES,
        replies::PendingReply::MAX_BODY_BYTES,
        replies::GetReply::MAX_BODY_BYTES,
        replies::AckReply::MAX_BODY_BYTES,
        replies::PushWakeReply::MAX_BODY_BYTES,
        replies::PushWakeReply::MAX_BODY_BYTES,
        replies::WorkChallengeReply::MAX_BODY_BYTES,
        replies::PutReply::MAX_BODY_BYTES,
        replies::PushWakeReply::MAX_BODY_BYTES,
    ];
    assert_eq!(maxima, REPLY_MAXIMA);
}

#[test]
fn unknown_put_success_is_never_gone_or_committed() {
    let reply = replies::PutReply {
        state: replies::PutState::from_code(1).unwrap(),
        ext: ext(),
    };
    assert!(matches!(
        encode_canonical_body(&reply),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(1)))
    ));
    let bytes = vec![1];
    assert!(matches!(
        decode_canonical_body::<replies::PutReply>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(1)))
    ));
}

#[test]
fn unknown_ack_has_no_canonical_mutation_and_copy_batches_are_ordered() {
    let ack = AckEntry {
        copy_id: CopyId::from_bytes([1; 32]),
        disposition: AckDisposition::from_code(9).unwrap(),
        ext: ext(),
    };
    assert!(matches!(
        encode_canonical_body(&ack),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(9)))
    ));
    let get = inbox::Get {
        ids: BoundedVec::new(vec![
            CopyId::from_bytes([2; 32]),
            CopyId::from_bytes([1; 32]),
        ])
        .unwrap(),
        byte_budget: 4096,
        ext: ext(),
    };
    assert!(encode_canonical_body(&get).is_err());
}

#[test]
fn request_put_rejects_smaller_class_and_large_copy_at_its_own_boundary() {
    let request = RequestPut {
        copy: CanonicalBytes::from_value(&copy(0)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![1; 32]).unwrap(),
            ext: ext(),
        })
        .unwrap(),
        ext: ext(),
    };
    assert!(encode_canonical_body(&request).is_err());
    assert!(CanonicalBytes::<Copy, 4329>::from_value(&copy(2)).is_err());
}

#[test]
fn empty_pending_is_valid_and_get_cannot_substitute_a_different_copy() {
    let empty = replies::PendingReply {
        items: BoundedVec::new(vec![]).unwrap(),
        next_after: 0,
        more: false,
        ext: ext(),
    };
    assert!(encode_canonical_body(&empty).is_ok());
    let wrong = replies::GetReply {
        index: 0,
        last: true,
        state: replies::GetState::BODY,
        id: CopyId::from_bytes([9; 32]),
        copy: Some(CanonicalBytes::from_value(&copy(1)).unwrap()),
        ext: ext(),
    };
    assert!(encode_canonical_body(&wrong).is_err());
}
