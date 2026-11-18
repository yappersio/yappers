//! Independent field-width arithmetic verifies the entire operation registry.

#![allow(clippy::indexing_slicing, clippy::unwrap_used)]

use super::{
    dispatch::validate_payload,
    error::ErrorReply,
    inbox,
    ops::{FrameKind, REPLY_MAXIMA, REQUEST_MAXIMA},
    replies, requests,
};
use crate::codec::{CanonicalBody, CanonicalWireError, UnknownPart};

macro_rules! maximum {
    ($ty:ty, $code:expr, $table:ident) => {
        assert_eq!(
            <$ty>::STRUCTURAL_MAX_BYTES,
            $table[$code - 1],
            stringify!($ty)
        );
        assert_eq!(<$ty>::MAX_BODY_BYTES, $table[$code - 1], stringify!($ty));
    };
}

#[test]
fn every_request_bound_matches_field_widths_and_registry() {
    maximum!(requests::Describe, 1, REQUEST_MAXIMA);
    maximum!(requests::Auth, 2, REQUEST_MAXIMA);
    maximum!(requests::Allocate, 3, REQUEST_MAXIMA);
    maximum!(requests::SlotSet, 4, REQUEST_MAXIMA);
    maximum!(requests::Reset, 5, REQUEST_MAXIMA);
    maximum!(requests::PlanSet, 6, REQUEST_MAXIMA);
    maximum!(requests::GrantBatch, 7, REQUEST_MAXIMA);
    maximum!(requests::RecordPut, 8, REQUEST_MAXIMA);
    maximum!(requests::RecordGet, 9, REQUEST_MAXIMA);
    maximum!(requests::Put, 10, REQUEST_MAXIMA);
    maximum!(requests::Status, 11, REQUEST_MAXIMA);
    maximum!(inbox::Pending, 12, REQUEST_MAXIMA);
    maximum!(inbox::Get, 13, REQUEST_MAXIMA);
    maximum!(inbox::Ack, 14, REQUEST_MAXIMA);
    maximum!(requests::PushSet, 15, REQUEST_MAXIMA);
    maximum!(requests::SiblingWake, 16, REQUEST_MAXIMA);
    maximum!(requests::WorkChallenge, 17, REQUEST_MAXIMA);
    maximum!(requests::RequestPut, 18, REQUEST_MAXIMA);
    maximum!(requests::SpaceWake, 19, REQUEST_MAXIMA);
}

#[test]
fn every_reply_bound_matches_field_widths_and_registry() {
    maximum!(replies::DescribeReply, 1, REPLY_MAXIMA);
    maximum!(replies::AuthReply, 2, REPLY_MAXIMA);
    maximum!(replies::ControlReply, 3, REPLY_MAXIMA);
    maximum!(replies::ControlReply, 4, REPLY_MAXIMA);
    maximum!(replies::ControlReply, 5, REPLY_MAXIMA);
    maximum!(replies::ControlReply, 6, REPLY_MAXIMA);
    maximum!(replies::GrantBatchReply, 7, REPLY_MAXIMA);
    maximum!(replies::RecordPutReply, 8, REPLY_MAXIMA);
    maximum!(replies::RecordGetReply, 9, REPLY_MAXIMA);
    maximum!(replies::PutReply, 10, REPLY_MAXIMA);
    maximum!(replies::StatusReply, 11, REPLY_MAXIMA);
    maximum!(replies::PendingReply, 12, REPLY_MAXIMA);
    maximum!(replies::GetReply, 13, REPLY_MAXIMA);
    maximum!(replies::AckReply, 14, REPLY_MAXIMA);
    maximum!(replies::PushWakeReply, 15, REPLY_MAXIMA);
    maximum!(replies::PushWakeReply, 16, REPLY_MAXIMA);
    maximum!(replies::WorkChallengeReply, 17, REPLY_MAXIMA);
    maximum!(replies::PutReply, 18, REPLY_MAXIMA);
    maximum!(replies::PushWakeReply, 19, REPLY_MAXIMA);
    assert_eq!(ErrorReply::STRUCTURAL_MAX_BYTES, 53);
    assert_eq!(ErrorReply::MAX_BODY_BYTES, 53);
}

#[test]
fn dispatcher_keeps_unknown_kinds_and_success_values_unknown() {
    assert!(matches!(
        validate_payload(FrameKind::from_code(0x14).unwrap(), &[]),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0x14)))
    ));
    assert!(matches!(
        validate_payload(FrameKind::from_code(0x193).unwrap(), &[]),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0x193)))
    ));
    assert!(matches!(
        validate_payload(FrameKind::PUT_REPLY, &[1]),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(1)))
    ));
    assert!(validate_payload(FrameKind::PUT_REPLY, &[0]).is_ok());
    assert!(validate_payload(FrameKind::PENDING, &[0, 0]).is_err());
    assert!(validate_payload(FrameKind::PENDING, &[0, 64]).is_ok());
    assert!(validate_payload(FrameKind::PENDING, &[0]).is_err());
}
