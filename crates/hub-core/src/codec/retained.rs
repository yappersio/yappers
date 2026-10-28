//! House canonical decoding that retains an understood envelope around unknown semantics.
//!
//! The returned value is not permission to interpret an unknown entry. Bounds,
//! canonical bytes and malformed structure remain hard failures.

#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{
    CanonicalBody, CanonicalWireError, ExtensionRegion, UnknownPart, serialize_canonical,
    shape_error, validate_canonical_body_len, validate_extensions,
};

/// Encodes counted opaque evidence while preserving future critical semantics.
/// This grants no authority: validators and signing APIs must still require Known.
/// Exact canonical shape and all represented byte/extension bounds are checked
/// by the same retained decoder, including each bounded canonical child.
pub fn encode_canonical_body_preserving_unknown<T: CanonicalBody>(
    value: &T,
) -> Result<Vec<u8>, CanonicalWireError> {
    let bytes = serialize_canonical(value, T::MAX_BODY_BYTES)?;
    decode_canonical_body_preserving_unknown::<T>(&bytes)?;
    Ok(bytes)
}

/// Decodes a canonical envelope while retaining its Unknown classification.
///
/// Callers must treat a present Unknown part as opaque, counted, no-rights data.
/// This is intended for open container entries and request envelopes; strict
/// authority APIs continue using `decode_canonical_body`. Unknown variants whose
/// trailing payload cannot be represented by this envelope remain an error.
pub fn decode_canonical_body_preserving_unknown<T: CanonicalBody>(
    bytes: &[u8],
) -> Result<(T, Option<UnknownPart>), CanonicalWireError> {
    validate_canonical_body_len::<T>(bytes.len())?;
    let value = match postcard::take_from_bytes::<T>(bytes) {
        Ok((value, remainder)) => {
            if !remainder.is_empty() {
                return Err(CanonicalWireError::TrailingBytes {
                    actual: remainder.len(),
                });
            }
            value
        }
        Err(postcard::Error::DeserializeUnexpectedEnd) if T::MAX_EXTENSION_BYTES > 0 => {
            let mut restored = bytes.to_vec();
            restored.push(0);
            let (value, remainder) = postcard::take_from_bytes::<T>(&restored).map_err(|_| {
                CanonicalWireError::Decode(postcard::Error::DeserializeUnexpectedEnd)
            })?;
            if !remainder.is_empty() || value.extensions().is_none_or(|ext| !ext.is_empty()) {
                return Err(CanonicalWireError::Decode(
                    postcard::Error::DeserializeUnexpectedEnd,
                ));
            }
            value
        }
        Err(error) => return Err(CanonicalWireError::Decode(error)),
    };
    if serialize_canonical(&value, usize::MAX)? != bytes {
        return Err(CanonicalWireError::NonCanonical);
    }
    validate_extensions(&value)?;
    let status = unknown_status(&value)?;
    Ok((value, status))
}

fn unknown_status<T: CanonicalBody>(value: &T) -> Result<Option<UnknownPart>, CanonicalWireError> {
    let mut unknown = match value.validate_nested_regions() {
        Ok(()) => None,
        Err(CanonicalWireError::Unknown(part)) => Some(part),
        Err(error) => return Err(error),
    };
    if let Err(error) = value.validate_shape() {
        match error.unknown_part() {
            Some(part) => {
                unknown.get_or_insert(part);
            }
            None => return Err(shape_error::<T>(error)),
        }
    }
    if let Some(field) = value
        .extensions()
        .and_then(ExtensionRegion::unknown_critical)
    {
        unknown.get_or_insert(UnknownPart::CriticalField(field));
    }
    Ok(unknown)
}
