//! Root-authorized friend history on its independent open-kind frame and ALPN.
//! Canonical validation grants no account access; proof verification precedes lookup.
#![deny(missing_docs)]
#![deny(warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod bodies;
mod decode;
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalShapeError},
    mailbox_next::mailbox_body,
};
pub use bodies::*;
pub use decode::{DecodedFriendRecoveryFrame, PayloadStatus};

crate::wire::open_u16_registry!(
    /// Open request/reply kind. Reply bit 0x80 does not derive a reply assignment.
    FriendRecoveryKind { NONE=0, READ=1, SNAPSHOT=129, PAGE=130, OUTCOME=255 }
);
impl crate::codec::ValidateField for FriendRecoveryKind {}
impl crate::mailbox_next::limits::WireMaximum for FriendRecoveryKind {
    const MAX: usize = 3;
}
crate::wire::open_u16_registry!(
    /// A refusal or absence; no code proves a successful history installation.
    FriendRecoveryOutcomeCode { NONE=0, NOT_FOUND=1, RETRY_LATER=2, REJECTED=3, UNSUPPORTED=4 }
);
impl crate::codec::ValidateField for FriendRecoveryOutcomeCode {}
impl crate::mailbox_next::limits::WireMaximum for FriendRecoveryOutcomeCode {
    const MAX: usize = 3;
}

mailbox_body! {
    /// Independent exact canonical history carrier with a nonzero read identity.
    FriendRecoveryFrame, max=262086, ext=64, {
        /// Open assigned kind; unknown request kinds receive Unsupported.
        kind: FriendRecoveryKind,
        /// Exact root-read identity, echoed by every snapshot, page or outcome.
        request_id: [u8; 16],
        /// Exact canonical child including its own independently bounded region.
        payload: BoundedBytes<RECOVERY_READ_PAGE_BYTES>,
    }; validate = validate_frame
}
mailbox_body! {
    /// Terminal refusal or absence for one stream; the connection remains usable.
    FriendRecoveryOutcome, max=38, ext=32, {
        /// Open outcome code; unknown values never imply a positive result.
        code: FriendRecoveryOutcomeCode,
        /// Exact raw request kind for Unsupported; zero for every other outcome.
        unsupported_kind: FriendRecoveryKind,
    }; validate = validate_outcome
}

impl FriendRecoveryKind {
    /// Whether bit 0x80 marks a reply, including a future reply kind.
    pub const fn is_reply(self) -> bool {
        self.code() & 0x80 != 0
    }
    /// Exact registered payload ceiling, or None for a future kind.
    pub const fn payload_limit(self) -> Option<usize> {
        match self {
            Self::READ => Some(RecoveryReadRequest::MAX_BODY_BYTES),
            Self::SNAPSHOT => Some(RecoveryReadSnapshot::MAX_BODY_BYTES),
            Self::PAGE => Some(RecoveryReadPage::MAX_BODY_BYTES),
            Self::OUTCOME => Some(FriendRecoveryOutcome::MAX_BODY_BYTES),
            _ => None,
        }
    }
}
impl crate::codec::WireBody for FriendRecoveryFrame {
    const MESSAGE_TYPE: crate::message::MessageType =
        crate::message::MessageType::FriendRecoveryFrame;
}

fn validate_frame(frame: &FriendRecoveryFrame) -> Result<(), CanonicalShapeError> {
    if frame.kind == FriendRecoveryKind::NONE || frame.request_id == [0; 16] {
        return Err(CanonicalShapeError::new("invalid friend history routing"));
    }
    if frame.payload.len()
        > frame
            .kind
            .payload_limit()
            .unwrap_or(RECOVERY_READ_PAGE_BYTES)
    {
        return Err(CanonicalShapeError::new(
            "friend history payload exceeds kind maximum",
        ));
    }
    Ok(())
}
fn validate_outcome(outcome: &FriendRecoveryOutcome) -> Result<(), CanonicalShapeError> {
    if outcome.code == FriendRecoveryOutcomeCode::NONE
        || outcome.code != FriendRecoveryOutcomeCode::UNSUPPORTED
            && outcome.unsupported_kind != FriendRecoveryKind::NONE
        || outcome.code == FriendRecoveryOutcomeCode::UNSUPPORTED
            && outcome.unsupported_kind == FriendRecoveryKind::NONE
    {
        return Err(CanonicalShapeError::new("invalid friend history outcome"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
