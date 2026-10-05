//! Canonical Postcard boundary for explicit Hub wire bodies.

use std::borrow::Cow;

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
    /// end, before its trailer, and its empty value encodes as one zero byte (`None`, `false`,
    /// `0`, an empty list), so a body an older build encoded without them still decodes, with them
    /// empty: an update never makes what an older build signed unreadable (owner, 2026-09-30).
    /// Core fields are never appended; they stay required.
    const APPENDED_FIELDS: usize = 0;
    /// Whether the encoding leaves empty appended fields off the body's end. A body with them all
    /// empty then encodes exactly as a build from before them encodes it, so that build still
    /// reads it, and a signature over it -- by an older build, or by a minimal client that writes
    /// only the core fields -- verifies over the bytes as signed. A body whose appended fields
    /// shipped encoded in full keeps `false`: its stored and signed bytes carry them.
    const OMITS_EMPTY_APPENDED: bool = false;
    /// Fixed-width bytes at the body's very end that follow its appended fields, such as an
    /// envelope's signature over the body before it. A missing appended field reads as empty just
    /// before them.
    const TRAILER_BYTES: usize = 0;

    /// How many of `APPENDED_FIELDS` this value's own shape ends with. A tagged body whose shapes
    /// differ, such as a session frame, appends a field to some of its shapes only: every other
    /// shape returns 0 and keeps exactly the encoding it had, never shortened on encode and never
    /// read with a missing field restored.
    fn appended_fields(&self) -> usize {
        Self::APPENDED_FIELDS
    }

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
    // The limit holds the canonical encoding, which may leave off one byte per empty appended
    // field; a body too long even without them is refused before it is written.
    let omittable = if T::OMITS_EMPTY_APPENDED {
        value.appended_fields()
    } else {
        0
    };
    if encoded_len.saturating_sub(omittable) > max_body_bytes {
        validate_canonical_body_len_with_limit::<T>(encoded_len, max_body_bytes)?;
    }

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
    if T::OMITS_EMPTY_APPENDED {
        omit_empty_appended::<T>(value.appended_fields(), &mut encoded);
    }
    validate_canonical_body_len_with_limit::<T>(encoded.len(), max_body_bytes)?;
    Ok(encoded)
}

/// Leaves the body's empty appended fields off its end: the most zero bytes before the trailer,
/// at most one per appended field of the value's shape, that decoding restores to exactly this
/// encoding.
fn omit_empty_appended<T: CanonicalBody>(appended_fields: usize, encoded: &mut Vec<u8>) {
    let Some(end) = encoded.len().checked_sub(T::TRAILER_BYTES) else {
        return;
    };
    let omitted = (1..=appended_fields.min(end))
        .take_while(|count| encoded[end - count] == 0)
        .filter(|count| {
            let mut shorter = encoded.clone();
            shorter.drain(end - count..end);
            parse_with_appended::<T>(&shorter).is_ok_and(|(_, parsed)| *parsed == **encoded)
        })
        .last();
    if let Some(count) = omitted {
        encoded.drain(end - count..end);
    }
}

pub fn decode_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    validate_canonical_body_len::<T>(bytes.len())?;
    let (value, parsed) = parse_with_appended::<T>(bytes)?;
    let canonical = encode_canonical_body(&value)?;
    // A body that omits empty appended fields has exactly one encoding, the bytes as sent; one
    // that encodes them in full reads an older body as if they had been sent empty.
    let expected = if T::OMITS_EMPTY_APPENDED {
        bytes
    } else {
        &*parsed
    };
    if canonical != expected {
        return Err(CanonicalWireError::NonCanonical);
    }
    Ok(value)
}

/// Parses `bytes` as a whole body, or, when they end before some of its appended fields (a body
/// from before those fields were appended, or one that omits them empty), with each missing field
/// read as empty: one zero byte just before the trailer, never more than the parsed value's shape
/// appends. Returns the value and the bytes parsed.
fn parse_with_appended<T: CanonicalBody>(
    bytes: &[u8],
) -> Result<(T, Cow<'_, [u8]>), CanonicalWireError> {
    let error = match parse_canonical_body::<T>(bytes) {
        Ok(value) => return Ok((value, Cow::Borrowed(bytes))),
        Err(error) => error,
    };
    if let Some(end) = bytes.len().checked_sub(T::TRAILER_BYTES) {
        let mut restored = bytes.to_vec();
        for restored_fields in 1..=T::APPENDED_FIELDS {
            restored.insert(end, 0);
            if let Ok(value) = parse_canonical_body::<T>(&restored)
                && restored_fields <= value.appended_fields()
            {
                return Ok((value, Cow::Owned(restored)));
            }
        }
    }
    Err(error)
}

/// Parses `bytes` as a whole body. The caller holds them to the body's limit: a body read with its
/// empty appended fields restored may exceed it by those bytes.
fn parse_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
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

    /// C25: a signed envelope that gained two optional fields after its first
    /// release, between its core field and its fixed-width signature.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestEnvelope {
        sequence: u16,
        first: Option<u8>,
        second: Option<BoundedBytes<4>>,
        signature: [u8; 4],
    }

    impl private::Sealed for TestEnvelope {}

    impl CanonicalBody for TestEnvelope {
        const BODY_NAME: &'static str = "test-envelope";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
        const APPENDED_FIELDS: usize = 2;
        const OMITS_EMPTY_APPENDED: bool = true;
        const TRAILER_BYTES: usize = 4;
    }

    /// The same envelope as a build from before its optional fields reads it.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestOlderEnvelope {
        sequence: u16,
        signature: [u8; 4],
    }

    impl private::Sealed for TestOlderEnvelope {}

    impl CanonicalBody for TestOlderEnvelope {
        const BODY_NAME: &'static str = "test-older-envelope";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    }

    const SIGNATURE: [u8; 4] = [0xa0, 0xa1, 0xa2, 0xa3];

    fn envelope(first: Option<u8>, second: Option<&[u8]>) -> TestEnvelope {
        TestEnvelope {
            sequence: 7,
            first,
            second: second.map(|bytes| BoundedBytes::new(bytes.to_vec()).unwrap()),
            signature: SIGNATURE,
        }
    }

    #[test]
    fn empty_appended_fields_are_omitted_so_the_body_encodes_as_an_older_build_wrote_it() {
        let older = encode_canonical_body(&TestOlderEnvelope {
            sequence: 7,
            signature: SIGNATURE,
        })
        .unwrap();
        assert_eq!(older, [7, 0xa0, 0xa1, 0xa2, 0xa3]);
        let core_only = envelope(None, None);
        assert_eq!(encode_canonical_body(&core_only).unwrap(), older);
        assert_eq!(
            decode_canonical_body::<TestEnvelope>(&older).unwrap(),
            core_only
        );
        // The empty fields written out in full are a second encoding, refused.
        for full in [
            [7, 0, 0xa0, 0xa1, 0xa2, 0xa3].as_slice(),
            &[7, 0, 0, 0xa0, 0xa1, 0xa2, 0xa3],
        ] {
            assert!(matches!(
                decode_canonical_body::<TestEnvelope>(full),
                Err(CanonicalWireError::NonCanonical)
            ));
        }
        // A field set before the trailer keeps the one before it.
        let second = envelope(None, Some(&[1]));
        assert_eq!(
            encode_canonical_body(&second).unwrap(),
            [7, 0, 1, 1, 1, 0xa0, 0xa1, 0xa2, 0xa3]
        );
    }

    #[test]
    fn every_mix_of_appended_fields_round_trips_once() {
        let seconds: [Option<&[u8]>; 4] = [None, Some(&[]), Some(&[0]), Some(&[1, 2])];
        for first in [None, Some(0), Some(7)] {
            for second in seconds {
                let value = envelope(first, second);
                let encoded = encode_canonical_body(&value).unwrap();
                assert_eq!(
                    decode_canonical_body::<TestEnvelope>(&encoded).unwrap(),
                    value,
                    "{first:?} {second:?}"
                );
                assert_eq!(&encoded[encoded.len() - 4..], SIGNATURE);
            }
        }
    }

    #[test]
    fn a_body_cut_short_of_its_core_or_trailer_still_fails() {
        for cut in [
            [7, 0xa0, 0xa1, 0xa2].as_slice(),
            &[0xa0, 0xa1, 0xa2, 0xa3],
            &[7, 1],
            &[],
        ] {
            assert!(
                decode_canonical_body::<TestEnvelope>(cut).is_err(),
                "{cut:?}"
            );
        }
        let mut shifted = encode_canonical_body(&envelope(Some(1), None)).unwrap();
        shifted.insert(0, 0);
        assert!(decode_canonical_body::<TestEnvelope>(&shifted).is_err());
    }

    #[test]
    fn an_older_reader_reads_a_core_only_body_and_refuses_only_one_with_new_fields() {
        let core_only = encode_canonical_body(&envelope(None, None)).unwrap();
        assert_eq!(
            decode_canonical_body::<TestOlderEnvelope>(&core_only).unwrap(),
            TestOlderEnvelope {
                sequence: 7,
                signature: SIGNATURE,
            }
        );
        for value in [envelope(Some(3), None), envelope(None, Some(&[1]))] {
            let encoded = encode_canonical_body(&value).unwrap();
            assert!(decode_canonical_body::<TestOlderEnvelope>(&encoded).is_err());
        }
    }

    /// A tagged body that appended a field to one of its shapes only: `last` is that field
    /// (zero is empty) when `tag` is 1, and a core field every other shape always carries.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestTagged {
        tag: u8,
        last: u8,
    }

    impl private::Sealed for TestTagged {}

    impl CanonicalBody for TestTagged {
        const BODY_NAME: &'static str = "test-tagged";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
        const APPENDED_FIELDS: usize = 1;
        const OMITS_EMPTY_APPENDED: bool = true;

        fn appended_fields(&self) -> usize {
            usize::from(self.tag == 1)
        }
    }

    #[test]
    fn only_a_shape_that_appended_a_field_omits_or_restores_it() {
        let appended = TestTagged { tag: 1, last: 0 };
        assert_eq!(encode_canonical_body(&appended).unwrap(), [1]);
        assert_eq!(decode_canonical_body::<TestTagged>(&[1]).unwrap(), appended);
        assert!(matches!(
            decode_canonical_body::<TestTagged>(&[1, 0]),
            Err(CanonicalWireError::NonCanonical)
        ));

        // A core field that happens to be zero keeps its byte, and a body missing it stays cut.
        let core = TestTagged { tag: 0, last: 0 };
        assert_eq!(encode_canonical_body(&core).unwrap(), [0, 0]);
        assert_eq!(decode_canonical_body::<TestTagged>(&[0, 0]).unwrap(), core);
        assert!(decode_canonical_body::<TestTagged>(&[0]).is_err());
    }
}
