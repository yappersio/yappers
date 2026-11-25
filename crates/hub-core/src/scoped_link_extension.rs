//! The bounded extension region the scoped invite and join link texts carry,
//! and the display hint carries inside its own signed bytes.
//!
//! The region is the house P-FORWARD-COMPAT extension encoding, not a second
//! grammar: a canonical body whose only field is its extension region. Even
//! fields are ignorable and kept verbatim; an unknown odd field is critical
//! and [`crate::codec::decode_canonical_body`] reports it as
//! [`crate::codec::UnknownPart::CriticalField`]. The empty region is the
//! one-byte zero length; field 0, duplicate fields and overlong varints are
//! refused by the shared codec.
//!
//! The body sits inside the link text after a Postcard varint byte length,
//! so a parser can find the bytes after it. [`decode_prefixed`] checks that
//! prefix is canonical and then hands the exact body to the shared decoder.

use serde::{Deserialize, Serialize};

use crate::codec::{
    CanonicalBody, CanonicalWireError, OpaqueExtensions, canonical_body, decode_canonical_body,
    encode_canonical_body,
};

/// The most bytes one link extension region may hold, excluding its length
/// prefix. This is a frozen format bound, as the house extension caps are.
pub const SCOPED_LINK_EXTENSION_BYTES: usize = 512;
/// The most bytes the display hint's own signed extension region may hold,
/// excluding its length prefix.
pub const SCOPED_LINK_HINT_EXTENSION_BYTES: usize = 256;

/// A scoped link's extension region: the house region and nothing else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedLinkExtension {
    pub ext: OpaqueExtensions,
}

canonical_body!(
    ScopedLinkExtension,
    "scoped-link-extension-v1",
    SCOPED_LINK_EXTENSION_BYTES + 2;
    ext = SCOPED_LINK_EXTENSION_BYTES
);

/// A display hint's signed extension region: the same house region under a
/// smaller cap, because it rides inside the already-bounded hint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedLinkHintExtension {
    pub ext: OpaqueExtensions,
}

canonical_body!(
    ScopedLinkHintExtension,
    "scoped-link-hint-extension-v1",
    SCOPED_LINK_HINT_EXTENSION_BYTES + 2;
    ext = SCOPED_LINK_HINT_EXTENSION_BYTES
);

/// Encodes `value` as one length-prefixed region. An empty region, which the
/// canonical body encoding omits, becomes the explicit one-byte zero length
/// so a text link still has an unambiguous field.
pub fn encode_prefixed<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    let mut bytes = encode_canonical_body(value)?;
    if bytes.is_empty() {
        bytes.push(0);
    }
    Ok(bytes)
}

/// Decodes one length-prefixed `T` from the front of `bytes`, returning it and
/// every byte after it. The prefix must be the canonical Postcard varint of
/// the body length, and the whole prefixed body is decoded by the house
/// canonical codec.
pub fn decode_prefixed<T: CanonicalBody>(bytes: &[u8]) -> Result<(T, &[u8]), CanonicalWireError> {
    let (len, rest) =
        postcard::take_from_bytes::<u32>(bytes).map_err(CanonicalWireError::Decode)?;
    let prefix_len = bytes.len() - rest.len();
    let canonical_len = postcard::to_allocvec(&len).map_err(CanonicalWireError::Encode)?;
    if bytes.get(..prefix_len) != Some(canonical_len.as_slice()) {
        return Err(CanonicalWireError::NonCanonical);
    }
    let len = usize::try_from(len).map_err(|_| CanonicalWireError::NonCanonical)?;
    let total = prefix_len
        .checked_add(len)
        .ok_or(CanonicalWireError::NonCanonical)?;
    let body = bytes.get(..total).ok_or(CanonicalWireError::Decode(
        postcard::Error::DeserializeUnexpectedEnd,
    ))?;
    let value = decode_canonical_body::<T>(if len == 0 { &[] } else { body })?;
    Ok((value, &bytes[total..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{UnknownPart, decode_canonical_body, encode_canonical_body};

    #[test]
    fn a_region_round_trips_and_keeps_an_even_field() {
        // Region entries: field 2, length 3, value 1 2 3, framed as a Postcard
        // byte string.
        let ext: ScopedLinkExtension = postcard::from_bytes(&[5, 2, 3, 1, 2, 3]).unwrap();
        let encoded = encode_prefixed(&ext).unwrap();
        assert_eq!(encoded, [5, 2, 3, 1, 2, 3]);
        let (decoded, rest) = decode_prefixed::<ScopedLinkExtension>(&encoded).unwrap();
        assert!(rest.is_empty());
        assert_eq!(decoded, ext);
        assert_eq!(encode_prefixed(&decoded).unwrap(), encoded);
    }

    #[test]
    fn an_unknown_critical_field_is_unknown() {
        let ext: ScopedLinkExtension = postcard::from_bytes(&[3, 5, 1, 0xAA]).unwrap();
        let encoded = encode_canonical_body(&ext).unwrap();
        assert!(matches!(
            decode_canonical_body::<ScopedLinkExtension>(&encoded),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
        ));
    }

    #[test]
    fn the_house_codec_refuses_field_zero_duplicates_and_bad_lengths() {
        for raw in [
            &[3, 0, 1, 0xAA][..],       // field 0
            &[6, 6, 1, 1, 6, 1, 2][..], // duplicate field
            &[3, 6, 4, 0xAA][..],       // value overruns
        ] {
            assert!(
                postcard::from_bytes::<ScopedLinkExtension>(raw).is_err(),
                "{raw:?}"
            );
        }
        assert_eq!(
            encode_prefixed(&ScopedLinkExtension::default()).unwrap(),
            [0]
        );
        assert_eq!(
            decode_prefixed::<ScopedLinkExtension>(&[0]).unwrap(),
            (ScopedLinkExtension::default(), &[][..])
        );
        let mut too_large = vec![0x81, 0x04];
        too_large.extend(std::iter::repeat_n(0, SCOPED_LINK_EXTENSION_BYTES + 1));
        assert!(decode_prefixed::<ScopedLinkExtension>(&too_large).is_err());
        assert!(matches!(
            decode_prefixed::<ScopedLinkExtension>(&[2, 0]),
            Err(CanonicalWireError::Decode(
                postcard::Error::DeserializeUnexpectedEnd
            ))
        ));
    }
}
