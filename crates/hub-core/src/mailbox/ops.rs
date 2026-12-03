//! Current request registry and bounded framing (I34).

use super::{error::ErrorReply, inbox, mailbox_body, replies, requests};
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalShapeError},
};

crate::wire::open_u16_registry!(
    /// Open operation family. NONE is only the no-related-operation error sentinel.
    /// A reply is the request code with bit 7 set, so a request code is 1..=126 (0 is
    /// `NONE`) and `ERROR = 255` is the error reply, although the registry type is `u16`.
    FrameKind { NONE=0, DESCRIBE=1, AUTH=2, ALLOCATE=3, SLOT_SET=4, RESET=5, PLAN_SET=6, GRANT_BATCH=7, RECORD_PUT=8, RECORD_GET=9, PUT=10, STATUS=11, PENDING=12, GET=13, ACK=14, PUSH_SET=15, SIBLING_WAKE=16, WORK_CHALLENGE=17, REQUEST_PUT=18, SPACE_WAKE=19, DESCRIBE_REPLY=129, AUTH_REPLY=130, ALLOCATE_REPLY=131, SLOT_SET_REPLY=132, RESET_REPLY=133, PLAN_SET_REPLY=134, GRANT_BATCH_REPLY=135, RECORD_PUT_REPLY=136, RECORD_GET_REPLY=137, PUT_REPLY=138, STATUS_REPLY=139, PENDING_REPLY=140, GET_REPLY=141, ACK_REPLY=142, PUSH_SET_REPLY=143, SIBLING_WAKE_REPLY=144, WORK_CHALLENGE_REPLY=145, REQUEST_PUT_REPLY=146, SPACE_WAKE_REPLY=147, ERROR=255 }
);
impl crate::codec::ValidateField for FrameKind {}

/// Current request count; replies are request code OR 0x80, not extra operations.
pub const OPERATION_COUNT: usize = 19;
/// Shared Hub frame message code allocated to the mailbox.
pub const MESSAGE_CODE: u16 = crate::message::MessageType::MailboxFrame.code();
/// Mailbox protocol ALPN.
pub const ALPN: &[u8] = crate::ALPN_MAILBOX;
/// Registered payload ceiling; frame overhead is derived from this and the full body ceiling.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 1_048_490;
/// Maximum canonical request body for each code, in order 01 through 12 hex.
pub const REQUEST_MAXIMA: [usize; OPERATION_COUNT] = [
    requests::Describe::MAX_BODY_BYTES,
    requests::Auth::MAX_BODY_BYTES,
    requests::Allocate::MAX_BODY_BYTES,
    requests::SlotSet::MAX_BODY_BYTES,
    requests::Reset::MAX_BODY_BYTES,
    requests::PlanSet::MAX_BODY_BYTES,
    requests::GrantBatch::MAX_BODY_BYTES,
    requests::RecordPut::MAX_BODY_BYTES,
    requests::RecordGet::MAX_BODY_BYTES,
    requests::Put::MAX_BODY_BYTES,
    requests::Status::MAX_BODY_BYTES,
    inbox::Pending::MAX_BODY_BYTES,
    inbox::Get::MAX_BODY_BYTES,
    inbox::Ack::MAX_BODY_BYTES,
    requests::PushSet::MAX_BODY_BYTES,
    requests::SiblingWake::MAX_BODY_BYTES,
    requests::WorkChallenge::MAX_BODY_BYTES,
    requests::RequestPut::MAX_BODY_BYTES,
    requests::SpaceWake::MAX_BODY_BYTES,
];
/// Maximum canonical reply body for each request, in the same order.
pub const REPLY_MAXIMA: [usize; OPERATION_COUNT] = [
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
/// Returns a registered bound; unknown codes are preserved as Unknown.
pub fn payload_limit(kind: FrameKind) -> Result<usize, CanonicalShapeError> {
    if kind == FrameKind::ERROR {
        return Ok(ErrorReply::MAX_BODY_BYTES);
    }
    let (code, limits) = if kind.code() & 0x80 != 0 {
        (kind.code() ^ 0x80, &REPLY_MAXIMA)
    } else {
        (kind.code(), &REQUEST_MAXIMA)
    };
    code.checked_sub(1)
        .and_then(|index| limits.get(usize::from(index)))
        .copied()
        .ok_or_else(|| CanonicalShapeError::unknown(kind.code()))
}

mailbox_body! {
    /// One bounded Hub mailbox frame; mutation request IDs are unique per connection.
    MailboxFrame, max=1048576, ext=64, {
        /// Open request/reply kind from the eighteen-operation registry.
        kind: FrameKind,
        /// Nonzero connection-scoped request identity.
        request_id: [u8; 16],
        /// Exact canonical operation body; unknown payloads never cause mutation.
        payload: BoundedBytes<MAX_FRAME_PAYLOAD_BYTES>,
    }; validate = validate_frame
}
fn validate_frame(value: &MailboxFrame) -> Result<(), CanonicalShapeError> {
    if value.request_id == [0; 16] {
        return Err(CanonicalShapeError::new("zero request identity"));
    }
    let limit = payload_limit(value.kind).unwrap_or(MAX_FRAME_PAYLOAD_BYTES);
    if value.payload.len() > limit {
        return Err(CanonicalShapeError::new(
            "operation payload exceeds registry maximum",
        ));
    }
    Ok(())
}

impl MailboxFrame {
    /// Maximum full Hub framing overhead, including code, request ID, length and E64.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    pub const MAX_WIRE_OVERHEAD_BYTES: usize =
        Self::MAX_BODY_BYTES - MAX_FRAME_PAYLOAD_BYTES + crate::frame::FRAME_HEADER_LEN;
}

impl crate::codec::WireBody for MailboxFrame {
    const MESSAGE_TYPE: crate::message::MessageType = crate::message::MessageType::MailboxFrame;
}
