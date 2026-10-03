//! Canonical Postcard boundary for explicit Hub wire bodies.

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    frame::{FrameError, decode_frame, encode_frame},
    message::MessageType,
};

pub(crate) mod private {
    pub trait Sealed {}
}

/// Marker implemented only by explicit canonical bodies owned by `hub-core`.
///
/// ```compile_fail
/// use hub_core::{codec::WireBody, message::MessageType};
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct ExternalBody;
///
/// impl WireBody for ExternalBody {
///     const MESSAGE_TYPE: MessageType = MessageType::Receipt;
/// }
/// ```
#[allow(private_bounds)]
pub trait CanonicalBody: private::Sealed + Serialize + DeserializeOwned {
    const BODY_NAME: &'static str;
    const MAX_BODY_BYTES: usize;
    /// How many fields were appended to this body after its first release. Each sits at the body's
    /// end, and its empty value encodes as one zero byte (`None`, `false`, `0`, an empty list), so
    /// a body an older build encoded without them still decodes, with them empty: an update never
    /// makes what an older build signed unreadable (owner, 2026-09-30). Core fields are never
    /// appended; they stay required.
    const APPENDED_FIELDS: usize = 0;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}

/// Canonical body that may appear directly after a Hub frame header.
#[allow(private_bounds)]
pub trait WireBody: CanonicalBody {
    const MESSAGE_TYPE: MessageType;
}

pub fn encode_canonical_body<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    encode_canonical_body_with_limit(value, T::MAX_BODY_BYTES)
}

fn encode_canonical_body_with_limit<T: CanonicalBody>(
    value: &T,
    max_body_bytes: usize,
) -> Result<Vec<u8>, CanonicalWireError> {
    value
        .validate_shape()
        .map_err(|error| CanonicalWireError::InvalidShape {
            body_name: T::BODY_NAME,
            error,
        })?;
    let encoded_len =
        postcard::experimental::serialized_size(value).map_err(CanonicalWireError::Encode)?;
    validate_canonical_body_len_with_limit::<T>(encoded_len, max_body_bytes)?;

    let mut encoded = vec![0_u8; encoded_len];
    let written = postcard::to_slice(value, &mut encoded)
        .map_err(CanonicalWireError::Encode)?
        .len();
    if written != encoded_len {
        return Err(CanonicalWireError::InconsistentEncodedLength {
            measured: encoded_len,
            written,
        });
    }
    Ok(encoded)
}

pub fn decode_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    let error = match decode_exact_canonical_body::<T>(bytes) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    // A body from before fields were appended ends early: each missing field reads as empty.
    if matches!(
        error,
        CanonicalWireError::Decode(postcard::Error::DeserializeUnexpectedEnd)
    ) {
        let mut padded = bytes.to_vec();
        for _ in 0..T::APPENDED_FIELDS {
            padded.extend([0]);
            match decode_exact_canonical_body::<T>(&padded) {
                Err(CanonicalWireError::Decode(postcard::Error::DeserializeUnexpectedEnd)) => {}
                result => return result,
            }
        }
    }
    Err(error)
}

fn decode_exact_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    validate_canonical_body_len::<T>(bytes.len())?;

    let (value, remainder) =
        postcard::take_from_bytes::<T>(bytes).map_err(CanonicalWireError::Decode)?;
    if !remainder.is_empty() {
        return Err(CanonicalWireError::TrailingBytes {
            actual: remainder.len(),
        });
    }

    value
        .validate_shape()
        .map_err(|error| CanonicalWireError::InvalidShape {
            body_name: T::BODY_NAME,
            error,
        })?;

    let canonical = encode_canonical_body(&value)?;
    if canonical != bytes {
        return Err(CanonicalWireError::NonCanonical);
    }

    Ok(value)
}

pub fn encode_wire_frame<T: WireBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    let body = encode_canonical_body(value)?;
    encode_frame(T::MESSAGE_TYPE, &body).map_err(CanonicalWireError::Frame)
}

pub fn decode_wire_frame<T: WireBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    let frame = decode_frame(bytes).map_err(CanonicalWireError::Frame)?;
    if frame.header.message_type() != T::MESSAGE_TYPE {
        return Err(CanonicalWireError::UnexpectedMessageType {
            expected: T::MESSAGE_TYPE,
            actual: frame.header.message_type(),
        });
    }
    decode_canonical_body(frame.body)
}

fn validate_canonical_body_len<T: CanonicalBody>(actual: usize) -> Result<(), CanonicalWireError> {
    validate_canonical_body_len_with_limit::<T>(actual, T::MAX_BODY_BYTES)
}

fn validate_canonical_body_len_with_limit<T: CanonicalBody>(
    actual: usize,
    max_body_bytes: usize,
) -> Result<(), CanonicalWireError> {
    if actual > max_body_bytes {
        return Err(CanonicalWireError::BodyTooLarge {
            body_name: T::BODY_NAME,
            actual,
            max: max_body_bytes,
        });
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum CanonicalWireError {
    #[error("canonical body is too large for {body_name}: {actual} > {max}")]
    BodyTooLarge {
        body_name: &'static str,
        actual: usize,
        max: usize,
    },
    #[error("failed to encode canonical body: {0}")]
    Encode(postcard::Error),
    #[error("failed to decode canonical body: {0}")]
    Decode(postcard::Error),
    #[error("canonical {body_name} shape is invalid: {error}")]
    InvalidShape {
        body_name: &'static str,
        error: CanonicalShapeError,
    },
    #[error("body encoded length changed between measurement and write: {measured} != {written}")]
    InconsistentEncodedLength { measured: usize, written: usize },
    #[error("body has trailing bytes: {actual}")]
    TrailingBytes { actual: usize },
    #[error("body uses a non-canonical encoding")]
    NonCanonical,
    #[error("unexpected message type: expected {expected:?}, got {actual:?}")]
    UnexpectedMessageType {
        expected: MessageType,
        actual: MessageType,
    },
    #[error(transparent)]
    Frame(FrameError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct CanonicalShapeError {
    reason: &'static str,
}

impl CanonicalShapeError {
    #[must_use]
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        self.reason
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::{
        bounded::{BoundedBytes, BoundedVec},
        governance::GovernanceRefs,
        ids::{AccountId, MailboxInboxId},
        limits::{ACCOUNT_VIEW_SNAPSHOT_BYTES, RECEIPT_BODY_BYTES},
        manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
        message::MessageType,
        view::{AccountReductionIdBody, AccountReductionSnapshot, derive_account_view_id},
        wire::WireVersion,
    };

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestReceiptBody {
        sequence: u16,
        payload: BoundedBytes<4>,
    }

    impl private::Sealed for TestReceiptBody {}

    impl CanonicalBody for TestReceiptBody {
        const BODY_NAME: &'static str = "test-receipt";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    }

    impl WireBody for TestReceiptBody {
        const MESSAGE_TYPE: MessageType = MessageType::Receipt;
    }

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestReceiptBytes(BoundedBytes<RECEIPT_BODY_BYTES>);

    impl private::Sealed for TestReceiptBytes {}

    impl CanonicalBody for TestReceiptBytes {
        const BODY_NAME: &'static str = "test-receipt-bytes";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    }

    impl WireBody for TestReceiptBytes {
        const MESSAGE_TYPE: MessageType = MessageType::Receipt;
    }

    #[test]
    fn canonical_body_and_frame_round_trip() {
        let value = TestReceiptBody {
            sequence: 7,
            payload: BoundedBytes::new(vec![1, 2, 3, 4]).unwrap(),
        };

        let body = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<TestReceiptBody>(&body).unwrap(),
            value
        );

        let frame = encode_wire_frame(&value).unwrap();
        assert_eq!(decode_wire_frame::<TestReceiptBody>(&frame).unwrap(), value);
    }

    #[test]
    fn canonical_body_rejects_trailing_and_truncated_bytes() {
        let value = TestReceiptBody {
            sequence: 1,
            payload: BoundedBytes::new(vec![7]).unwrap(),
        };
        let mut trailing = encode_canonical_body(&value).unwrap();
        trailing.push(0);

        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&trailing),
            Err(CanonicalWireError::TrailingBytes { actual: 1 })
        ));

        let mut truncated = encode_canonical_body(&value).unwrap();
        truncated.pop();
        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&truncated),
            Err(CanonicalWireError::Decode(_))
        ));
    }

    #[test]
    fn canonical_body_rejects_overlong_varint() {
        // sequence=1 encoded as an overlong two-byte varint, followed by empty bytes.
        let non_canonical = [0x81, 0x00, 0x00];

        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&non_canonical),
            Err(CanonicalWireError::NonCanonical)
        ));
    }

    #[test]
    fn canonical_frame_rejects_wrong_registered_body_type() {
        let value = TestReceiptBody {
            sequence: 1,
            payload: BoundedBytes::new(vec![]).unwrap(),
        };
        let mut frame = encode_wire_frame(&value).unwrap();
        frame[6..8].copy_from_slice(&MessageType::Packet.code().to_be_bytes());

        assert!(matches!(
            decode_wire_frame::<TestReceiptBody>(&frame),
            Err(CanonicalWireError::UnexpectedMessageType {
                expected: MessageType::Receipt,
                actual: MessageType::Packet,
            })
        ));
    }

    #[test]
    fn canonical_encoding_accepts_exact_limit_and_rejects_plus_one() {
        let exact_payload = vec![0_u8; RECEIPT_BODY_BYTES - 2];
        let exact = TestReceiptBytes(BoundedBytes::new(exact_payload).unwrap());
        assert_eq!(
            encode_canonical_body(&exact).unwrap().len(),
            RECEIPT_BODY_BYTES
        );

        let oversized_payload = vec![0_u8; RECEIPT_BODY_BYTES - 1];
        let oversized = TestReceiptBytes(BoundedBytes::new(oversized_payload).unwrap());
        assert!(matches!(
            encode_canonical_body(&oversized),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "test-receipt-bytes",
                actual,
                max: RECEIPT_BODY_BYTES,
            }) if actual == RECEIPT_BODY_BYTES + 1
        ));
    }

    #[test]
    fn account_view_snapshot_limit_accepts_boundary_and_rejects_plus_one() {
        assert!(
            validate_canonical_body_len::<AccountReductionSnapshot>(ACCOUNT_VIEW_SNAPSHOT_BYTES)
                .is_ok()
        );
        assert!(matches!(
            validate_canonical_body_len::<AccountReductionSnapshot>(
                ACCOUNT_VIEW_SNAPSHOT_BYTES + 1
            ),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "account-view-snapshot-v1",
                actual,
                max,
            }) if actual == ACCOUNT_VIEW_SNAPSHOT_BYTES + 1
                && max == ACCOUNT_VIEW_SNAPSHOT_BYTES
        ));
    }

    #[test]
    fn account_view_snapshot_full_encoder_enforces_injected_limit_and_public_constant() {
        let account_id = AccountId::from_bytes([1; 32]);
        let manifest_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
        };
        let id_body = AccountReductionIdBody {
            version: WireVersion::new(),
            account_id,
            manifest: DeviceManifest {
                version: WireVersion::new(),
                manifest_id: derive_manifest_id(&manifest_body).unwrap(),
                id_body: manifest_body,
            },
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            profile: None,
            contacts: BoundedVec::new(Vec::new()).unwrap(),
            space_directory: BoundedVec::new(Vec::new()).unwrap(),
            activity_retention: None,
            activity: BoundedVec::new(Vec::new()).unwrap(),
        };
        let snapshot = AccountReductionSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        };
        let encoded = encode_canonical_body(&snapshot).unwrap();
        let exact_len = encoded.len();

        assert_eq!(
            encode_canonical_body_with_limit(&snapshot, exact_len).unwrap(),
            encoded
        );
        assert!(matches!(
            encode_canonical_body_with_limit(&snapshot, exact_len - 1),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "account-view-snapshot-v1",
                actual,
                max,
            }) if actual == exact_len && max == exact_len - 1
        ));
        assert_eq!(
            encode_canonical_body(&snapshot).unwrap(),
            encode_canonical_body_with_limit(&snapshot, ACCOUNT_VIEW_SNAPSHOT_BYTES).unwrap()
        );
    }
}
