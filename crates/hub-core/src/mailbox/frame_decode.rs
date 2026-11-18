//! Two-step envelope/payload decoding retains response routing for future requests.

use super::{
    dispatch::validate_payload,
    error::{ErrorCode, ErrorReply},
    ops::{FrameKind, MailboxFrame},
};
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalWireError, UnknownPart, WireBody, decode_canonical_body_preserving_unknown,
        encode_canonical_body,
    },
};

/// Semantic payload classification, separate from its intact request envelope.
#[derive(Debug)]
pub enum PayloadStatus {
    /// The registered payload shape is understood; authorization is still required.
    Known,
    /// The operation or a child is unsupported, without losing the outer kind.
    Unknown {
        /// Raw outer operation kind to name in Unsupported; never an inner state code.
        operation: FrameKind,
        /// Diagnostic child/field/kind reason, which grants no effects.
        part: UnknownPart,
    },
    /// The envelope is canonical but its registered payload is malformed.
    Malformed(CanonicalWireError),
}

/// Canonical frame retained even when its payload cannot be interpreted.
pub struct DecodedMailboxFrame {
    /// Nonzero request ID and exact raw kind/payload/extension bytes.
    pub frame: MailboxFrame,
    /// Required semantic check before dispatching any effects.
    pub payload: PayloadStatus,
}

impl MailboxFrame {
    /// Reads an envelope first, then classifies payload semantics without hand parsing.
    pub fn decode_with_payload_status(
        bytes: &[u8],
    ) -> Result<DecodedMailboxFrame, CanonicalWireError> {
        let (frame, unknown) = decode_canonical_body_preserving_unknown::<Self>(bytes)?;
        let payload = match unknown {
            Some(part) => PayloadStatus::Unknown {
                operation: frame.kind,
                part,
            },
            None => frame.payload_status(),
        };
        Ok(DecodedMailboxFrame { frame, payload })
    }

    /// Applies the same two-step decoding after the existing shared Hub frame boundary.
    pub fn decode_wire_with_payload_status(
        bytes: &[u8],
    ) -> Result<DecodedMailboxFrame, CanonicalWireError> {
        let wire = crate::frame::decode_frame(bytes).map_err(crate::codec::frame_error)?;
        if wire.header.message_type() != Self::MESSAGE_TYPE {
            return Err(CanonicalWireError::UnexpectedMessageType {
                expected: Self::MESSAGE_TYPE,
                actual: wire.header.message_type(),
            });
        }
        Self::decode_with_payload_status(wire.body)
    }

    /// Classifies an intact payload; an inner state is never reported as its operation.
    pub fn payload_status(&self) -> PayloadStatus {
        match validate_payload(self.kind, self.payload.as_slice()) {
            Ok(()) => PayloadStatus::Known,
            Err(CanonicalWireError::Unknown(part)) => PayloadStatus::Unknown {
                operation: self.kind,
                part,
            },
            Err(error) => PayloadStatus::Malformed(error),
        }
    }
}

impl DecodedMailboxFrame {
    /// Builds Unsupported for a request while preserving its exact routing identity.
    /// Responses and Error frames never cause an error-response loop.
    pub fn unsupported_reply(&self) -> Result<Option<MailboxFrame>, CanonicalWireError> {
        if !matches!(self.payload, PayloadStatus::Unknown { .. })
            || self.frame.kind.code() & 0x80 != 0
        {
            return Ok(None);
        }
        let bytes = encode_canonical_body(&ErrorReply {
            code: ErrorCode::UNSUPPORTED,
            retry_after_ms: 0,
            current_revision: 0,
            unsupported_kind: self.frame.kind,
            ext: Default::default(),
        })?;
        let actual = bytes.len();
        let payload = BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
            body_name: "mailbox-error",
            actual,
            max: 1048490,
        })?;
        Ok(Some(MailboxFrame {
            kind: FrameKind::ERROR,
            request_id: self.frame.request_id,
            payload,
            ext: Default::default(),
        }))
    }
}

#[cfg(test)]
mod tests {
    //! Future operations and fields do not poison the following supported request.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::{decode_canonical_body, encode_wire_frame};

    fn frame(kind: FrameKind, payload: Vec<u8>) -> MailboxFrame {
        MailboxFrame {
            kind,
            request_id: [9; 16],
            payload: BoundedBytes::new(payload).unwrap(),
            ext: Default::default(),
        }
    }
    #[test]
    fn unsupported_names_the_outer_kind_and_session_can_continue() {
        for input in [
            frame(FrameKind::from_code(0x14).unwrap(), vec![]),
            frame(FrameKind::PENDING, vec![0, 1, 3, 3, 1, 9]),
        ] {
            let encoded = encode_wire_frame(&input).unwrap();
            let decoded = MailboxFrame::decode_wire_with_payload_status(&encoded).unwrap();
            assert!(
                matches!(decoded.payload,PayloadStatus::Unknown{operation,..} if operation==input.kind)
            );
            let reply = decoded.unsupported_reply().unwrap().unwrap();
            assert_eq!(reply.request_id, input.request_id);
            let error: ErrorReply = decode_canonical_body(reply.payload.as_slice()).unwrap();
            assert_eq!(error.code, ErrorCode::UNSUPPORTED);
            assert_eq!(error.unsupported_kind, input.kind);
        }
        let next = frame(FrameKind::PENDING, vec![0, 1]);
        let decoded =
            MailboxFrame::decode_wire_with_payload_status(&encode_wire_frame(&next).unwrap())
                .unwrap();
        assert!(matches!(decoded.payload, PayloadStatus::Known));
    }
    #[test]
    fn inner_state_and_malformed_payload_keep_their_operation_identity() {
        let input = frame(FrameKind::PUT_REPLY, vec![1]);
        let decoded =
            MailboxFrame::decode_with_payload_status(&encode_canonical_body(&input).unwrap())
                .unwrap();
        assert!(matches!(
            decoded.payload,
            PayloadStatus::Unknown {
                operation: FrameKind::PUT_REPLY,
                part: UnknownPart::Kind(1)
            }
        ));
        assert!(decoded.unsupported_reply().unwrap().is_none());
        let input = frame(FrameKind::PENDING, vec![0]);
        let decoded =
            MailboxFrame::decode_with_payload_status(&encode_canonical_body(&input).unwrap())
                .unwrap();
        assert!(matches!(decoded.payload, PayloadStatus::Malformed(_)));
        assert_eq!(decoded.frame.request_id, [9; 16]);
    }
    #[test]
    fn an_unknown_even_extension_field_is_ignored_and_the_payload_stays_known() {
        let mut input = frame(FrameKind::PENDING, vec![0, 1]);
        input.ext.unknown.push(2, vec![7]);
        let decoded =
            MailboxFrame::decode_with_payload_status(&encode_canonical_body(&input).unwrap())
                .unwrap();
        assert!(matches!(decoded.payload, PayloadStatus::Known));
        assert_eq!(decoded.frame.request_id, input.request_id);
    }

    #[test]
    fn unknown_outer_extension_retains_a_routable_envelope() {
        let mut input = frame(FrameKind::PENDING, vec![0, 1]);
        input.ext.unknown.push(3, vec![7]);
        let decoded =
            MailboxFrame::decode_with_payload_status(&encode_canonical_body(&input).unwrap())
                .unwrap();
        assert!(matches!(
            decoded.payload,
            PayloadStatus::Unknown {
                part: UnknownPart::CriticalField(3),
                ..
            }
        ));
        assert!(decoded.unsupported_reply().unwrap().is_some());
    }
}
