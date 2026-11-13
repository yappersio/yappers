//! Two-step envelope/child decoding preserves routing for Unsupported without effects.
use super::*;
use crate::codec::{
    CanonicalWireError, UnknownPart, WireBody, decode_canonical_body,
    decode_canonical_body_preserving_unknown, encode_canonical_body,
};

/// Interpretation of the independent canonical child after its envelope is retained.
#[derive(Debug)]
pub enum PayloadStatus {
    /// Understood shape; proof and authenticated endpoint checks are still required.
    Known,
    /// Future kind or critical region retained without authorization or effects.
    Unknown(UnknownPart),
    /// Known child has malformed canonical bytes.
    Malformed(CanonicalWireError),
}
/// Intact routing and payload, even when this build cannot interpret the request.
pub struct DecodedFriendRecoveryFrame {
    /// Exact canonical envelope with nonzero request ID and valid per-kind size.
    pub frame: FriendRecoveryFrame,
    /// Child semantic status required before processing account state.
    pub payload: PayloadStatus,
}
impl FriendRecoveryFrame {
    /// Decodes the canonical envelope before classifying future/malformed children.
    pub fn decode_with_payload_status(
        bytes: &[u8],
    ) -> Result<DecodedFriendRecoveryFrame, CanonicalWireError> {
        let (frame, unknown) = decode_canonical_body_preserving_unknown::<Self>(bytes)?;
        let payload = match unknown {
            Some(part) => PayloadStatus::Unknown(part),
            None => frame.payload_status(),
        };
        Ok(DecodedFriendRecoveryFrame { frame, payload })
    }
    /// Applies the same boundary after the fixed shared Hub frame header.
    pub fn decode_wire_with_payload_status(
        bytes: &[u8],
    ) -> Result<DecodedFriendRecoveryFrame, CanonicalWireError> {
        let wire = crate::frame::decode_frame(bytes).map_err(crate::codec::frame_error)?;
        if wire.header.message_type() != Self::MESSAGE_TYPE {
            return Err(CanonicalWireError::UnexpectedMessageType {
                expected: Self::MESSAGE_TYPE,
                actual: wire.header.message_type(),
            });
        }
        Self::decode_with_payload_status(wire.body)
    }
    /// Classifies the child alone; a raw unknown kind never means malformed.
    pub fn payload_status(&self) -> PayloadStatus {
        let result = match self.kind {
            FriendRecoveryKind::READ => {
                decode_canonical_body::<RecoveryReadRequest>(self.payload.as_slice()).map(|_| ())
            }
            FriendRecoveryKind::SNAPSHOT => {
                decode_canonical_body::<RecoveryReadSnapshot>(self.payload.as_slice()).map(|_| ())
            }
            FriendRecoveryKind::PAGE => {
                decode_canonical_body::<RecoveryReadPage>(self.payload.as_slice()).map(|_| ())
            }
            FriendRecoveryKind::OUTCOME => {
                decode_canonical_body::<FriendRecoveryOutcome>(self.payload.as_slice()).map(|_| ())
            }
            _ => Err(CanonicalWireError::Unknown(UnknownPart::Kind(
                self.kind.code(),
            ))),
        };
        match result {
            Ok(()) => PayloadStatus::Known,
            Err(CanonicalWireError::Unknown(part)) => PayloadStatus::Unknown(part),
            Err(error) => PayloadStatus::Malformed(error),
        }
    }
}
impl DecodedFriendRecoveryFrame {
    /// Builds Unsupported only for an unsupported request; replies never cause loops.
    pub fn unsupported_reply(&self) -> Result<Option<FriendRecoveryFrame>, CanonicalWireError> {
        if self.frame.kind.is_reply() || !matches!(self.payload, PayloadStatus::Unknown(_)) {
            return Ok(None);
        }
        let bytes = encode_canonical_body(&FriendRecoveryOutcome {
            code: FriendRecoveryOutcomeCode::UNSUPPORTED,
            unsupported_kind: self.frame.kind,
            ext: Default::default(),
        })?;
        let actual = bytes.len();
        Ok(Some(FriendRecoveryFrame {
            kind: FriendRecoveryKind::OUTCOME,
            request_id: self.frame.request_id,
            payload: BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "FriendRecoveryOutcome",
                actual,
                max: FriendRecoveryOutcome::MAX_BODY_BYTES,
            })?,
            ext: Default::default(),
        }))
    }
}
