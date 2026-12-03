//! Purpose-bound admission carriers; ordinary contact PUT never demands work.

use super::mailbox_body;
use crate::codec::CanonicalBytes;
use crate::{bounded::BoundedBytes, codec::CanonicalShapeError, wire::Ed25519Signature};

crate::wire::open_u16_registry!(
    /// Separate admission pools bound into the signed work challenge.
    WorkPurpose { REQUEST = 0, SIGNUP = 1 }
);
impl crate::codec::ValidateField for WorkPurpose {}

crate::wire::open_u16_registry!(
    /// Open invitation or proof-of-work admission carrier.
    AdmissionKind { INVITATION = 0, WORK = 1 }
);
impl crate::codec::ValidateField for AdmissionKind {}

mailbox_body! {
    /// Short-lived signed Argon2id challenge bound to one writer and request body.
    WorkOffer, max=270, ext=64, {
        /// Public request 0 or signup 1; these admission pools are separate.
        purpose: WorkPurpose,
        /// Request entry, or zero for signup.
        entry_id: [u8; 16],
        /// Request subject or signup allocation identity.
        subject: [u8; 32],
        /// Hash of the exact admitted body's non-work fields.
        body_hash: [u8; 32],
        /// Transport identity to which this offer is bound.
        writer_endpoint: [u8; 32],
        /// Expiry in Unix milliseconds, at most two minutes after issue.
        expires_at: u64,
        /// Leading zero bits, zero through the published ceiling [`MAX_WORK_BITS`].
        bits: u8,
        /// Fresh server challenge nonce.
        nonce: [u8; 16],
        /// Endpoint signature including StoreId under hub.mailbox.request-work.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_offer
}
/// The published ceiling of a work offer's difficulty, in leading zero bits:
/// the solver's own ceiling (past it a phone works for hours).
///
/// bound: object -- a value range of one field, not a count.
pub const MAX_WORK_BITS: u8 = crate::request_work::MAX_REQUEST_WORK_BITS;

fn validate_offer(value: &WorkOffer) -> Result<(), CanonicalShapeError> {
    if !value.purpose.is_known() {
        return Err(CanonicalShapeError::unknown(value.purpose.code()));
    }
    if value.bits > MAX_WORK_BITS {
        return Err(CanonicalShapeError::new(
            "work difficulty exceeds the published ceiling",
        ));
    }
    if value.purpose == WorkPurpose::SIGNUP && value.entry_id != [0; 16] {
        return Err(CanonicalShapeError::new("signup work requires zero entry"));
    }
    Ok(())
}
mailbox_body! {
    /// Exact offer and existing RequestWork nonce, without a second difficulty.
    WorkProof, max=352, ext=64, {
        /// Immutable signed offer honored until expiry.
        offer: CanonicalBytes<WorkOffer, 270>,
        /// Existing Argon2id solution nonce.
        solution: [u8; 16],
    }
}
mailbox_body! {
    /// Invitation or work admission, kept separate from ordinary contact grants.
    Admission, max=421, ext=64, {
        /// Invitation token 0 or canonical WorkProof 1.
        kind: AdmissionKind,
        /// Raw 32-byte token or complete canonical WorkProof bytes.
        payload: BoundedBytes<352>,
    }; validate = validate_admission
}
fn validate_admission(value: &Admission) -> Result<(), CanonicalShapeError> {
    match value.kind {
        AdmissionKind::INVITATION if value.payload.len() == 32 => Ok(()),
        AdmissionKind::INVITATION => Err(CanonicalShapeError::new(
            "invitation token must contain 32 bytes",
        )),
        AdmissionKind::WORK => {
            crate::codec::decode_canonical_body::<WorkProof>(value.payload.as_slice())
                .map(|_| ())
                .map_err(super::validation::child_error)
        }
        kind => Err(CanonicalShapeError::unknown(kind.code())),
    }
}
