//! Registry-directed canonical validation for each supported frame payload.

use super::{error::ErrorReply, inbox, ops::FrameKind, replies, requests};
use crate::codec::{CanonicalWireError, UnknownPart, decode_canonical_body};

/// Validates one complete operation payload with its exact request/reply schema.
///
/// Unknown kinds or future critical children stay `Unknown`; this function never
/// grants authorization or interprets a refusal as successful delivery.
pub fn validate_payload(kind: FrameKind, bytes: &[u8]) -> Result<(), CanonicalWireError> {
    macro_rules! body {
        ($ty:ty) => {
            decode_canonical_body::<$ty>(bytes).map(|_| ())
        };
    }
    match kind {
        FrameKind::DESCRIBE => body!(requests::Describe),
        FrameKind::AUTH => body!(requests::Auth),
        FrameKind::ALLOCATE | FrameKind::SLOT_SET => body!(requests::ControlMutation),
        FrameKind::RESET => body!(requests::Reset),
        FrameKind::PLAN_SET => body!(requests::PlanSet),
        FrameKind::GRANT_BATCH => body!(requests::GrantBatch),
        FrameKind::RECORD_PUT => body!(requests::RecordPut),
        FrameKind::RECORD_GET => body!(requests::RecordGet),
        FrameKind::PUT => body!(requests::Put),
        FrameKind::STATUS => body!(requests::Status),
        FrameKind::PENDING => body!(inbox::Pending),
        FrameKind::GET => body!(inbox::Get),
        FrameKind::ACK => body!(inbox::Ack),
        FrameKind::PUSH_SET => body!(requests::PushSet),
        FrameKind::SIBLING_WAKE => body!(requests::SiblingWake),
        FrameKind::WORK_CHALLENGE => body!(requests::WorkChallenge),
        FrameKind::REQUEST_PUT => body!(requests::RequestPut),
        FrameKind::SPACE_WAKE => body!(requests::SpaceWake),
        FrameKind::DESCRIBE_REPLY => body!(replies::DescribeReply),
        FrameKind::AUTH_REPLY => body!(replies::AuthReply),
        FrameKind::ALLOCATE_REPLY
        | FrameKind::SLOT_SET_REPLY
        | FrameKind::RESET_REPLY
        | FrameKind::PLAN_SET_REPLY => body!(replies::ControlReply),
        FrameKind::GRANT_BATCH_REPLY => body!(replies::GrantBatchReply),
        FrameKind::RECORD_PUT_REPLY => body!(replies::RecordPutReply),
        FrameKind::RECORD_GET_REPLY => body!(replies::RecordGetReply),
        FrameKind::PUT_REPLY | FrameKind::REQUEST_PUT_REPLY => body!(replies::PutReply),
        FrameKind::STATUS_REPLY => body!(replies::StatusReply),
        FrameKind::PENDING_REPLY => body!(replies::PendingReply),
        FrameKind::GET_REPLY => body!(replies::GetReply),
        FrameKind::ACK_REPLY => body!(replies::AckReply),
        FrameKind::PUSH_SET_REPLY | FrameKind::SIBLING_WAKE_REPLY | FrameKind::SPACE_WAKE_REPLY => {
            body!(replies::PushWakeReply)
        }
        FrameKind::WORK_CHALLENGE_REPLY => body!(replies::WorkChallengeReply),
        FrameKind::ERROR => body!(ErrorReply),
        unknown => Err(CanonicalWireError::Unknown(UnknownPart::Kind(
            unknown.code(),
        ))),
    }
}
