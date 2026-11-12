//! Explicit service refusal codes; unknown values never become acceptance.

use super::{mailbox_body, ops::FrameKind};
use crate::codec::CanonicalShapeError;

crate::wire::open_u16_registry!(
    /// Open scoped error family; future errors never imply success.
    ErrorCode { UPDATE_REQUIRED=1, MALFORMED=2, AUTH_FAILED=3, ADMISSION_DENIED=4, CONFLICT=5, STALE_CONTROL=6, EXPIRED=7, QUOTA=8, STORE_FULL=9, RETRY_LATER=10, NOT_FOUND=11, CONTROL_REBUILD_REQUIRED=12, INTEGRITY_FAILURE=13, UNSUPPORTED=14, WORK_REQUIRED=15, ACCOUNT_NOT_ALLOWED=16, ALLOCATION_CLOSED=17 }
);
impl crate::codec::ValidateField for ErrorCode {}

/// Known-family mismatch requiring a supported build.
pub const UPDATE_REQUIRED: ErrorCode = ErrorCode::UPDATE_REQUIRED;
/// Noncanonical, truncated or structurally invalid request.
pub const MALFORMED: ErrorCode = ErrorCode::MALFORMED;
/// Missing or invalid possession/account authority proof.
pub const AUTH_FAILED: ErrorCode = ErrorCode::AUTH_FAILED;
/// Unknown/revoked grant or otherwise denied admission.
pub const ADMISSION_DENIED: ErrorCode = ErrorCode::ADMISSION_DENIED;
/// Conflicting control state; never a body-versus-tombstone probe result.
pub const CONFLICT: ErrorCode = ErrorCode::CONFLICT;
/// Request carries an older accepted control revision.
pub const STALE_CONTROL: ErrorCode = ErrorCode::STALE_CONTROL;
/// Original frozen copy deadline is outside the allowed validity interval.
pub const EXPIRED: ErrorCode = ErrorCode::EXPIRED;
/// Allocation, grant or plan ceiling would be exceeded.
pub const QUOTA: ErrorCode = ErrorCode::QUOTA;
/// Global physical or charged storage has no admission headroom.
pub const STORE_FULL: ErrorCode = ErrorCode::STORE_FULL;
/// Transient bounded scheduling pressure; no extra work puzzle is requested.
pub const RETRY_LATER: ErrorCode = ErrorCode::RETRY_LATER;
/// Requested immutable record or resource does not exist.
pub const NOT_FOUND: ErrorCode = ErrorCode::NOT_FOUND;
/// Current signed control must be reconciled before admission can resume.
pub const CONTROL_REBUILD_REQUIRED: ErrorCode = ErrorCode::CONTROL_REBUILD_REQUIRED;
/// Authenticated material failed its expected integrity contract.
pub const INTEGRITY_FAILURE: ErrorCode = ErrorCode::INTEGRITY_FAILURE;
/// Destination does not support the named raw operation kind.
pub const UNSUPPORTED: ErrorCode = ErrorCode::UNSUPPORTED;
/// Signup or public-request admission requires purpose-bound work.
pub const WORK_REQUIRED: ErrorCode = ErrorCode::WORK_REQUIRED;
/// This service does not admit the authenticated account as an allocation owner.
pub const ACCOUNT_NOT_ALLOWED: ErrorCode = ErrorCode::ACCOUNT_NOT_ALLOWED;
/// The root closed this old receiving allocation; senders need a fresh contact ticket.
pub const ALLOCATION_CLOSED: ErrorCode = ErrorCode::ALLOCATION_CLOSED;

mailbox_body! {
    /// Error reply, frame kind 0xff, with a scoped retry or reconciliation hint.
    ErrorReply, max=53, ext=32, {
        /// Open error code; current refusal codes are 1 through 17. An unknown code
        /// with a nonzero retry hint is a retry-later refusal, never success.
        code: ErrorCode,
        /// Retry delay hint in milliseconds, not an expiry or work demand.
        retry_after_ms: u32,
        /// Reserved reconciliation hint; current services emit zero. Clients use
        /// fresh Auth/current signed control to establish a revision floor.
        current_revision: u64,
        /// Raw requested kind only for UNSUPPORTED; zero for other errors.
        unsupported_kind: FrameKind,
    }; validate = validate_error
}

fn validate_error(value: &ErrorReply) -> Result<(), CanonicalShapeError> {
    // A newer service's refusal with a retry hint reads as retry-later; one
    // without a hint stays unknown.
    if !value.code.is_known() && value.retry_after_ms == 0 {
        return Err(CanonicalShapeError::unknown(value.code.code()));
    }
    if value.code != UNSUPPORTED && value.unsupported_kind != FrameKind::NONE {
        return Err(CanonicalShapeError::new(
            "only unsupported may name an unknown kind",
        ));
    }
    Ok(())
}
