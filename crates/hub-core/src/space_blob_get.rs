//! Canonical Hub authorization intent for one raw Iroh Blob GET.

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use crate::{
    bounded::{BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{CiphertextBlobHash, SpaceBlobGetIntentDigest},
    wire::{WireVersion, open_u16_registry},
};

pub const SPACE_BLOB_GET_INTENT_BYTES: usize = 2 * 1_024 + crate::limits::SMALL_EXTENSION_BYTES;
pub const SPACE_BLOB_GET_INTERVALS: usize = 64;

pub type SpaceBlobChunkRanges = BoundedVec<SpaceBlobChunkRange, SPACE_BLOB_GET_INTERVALS>;

open_u16_registry!(
    /// Hub-owned format selector. Version 1 authorizes only a raw blob. Open: an intent naming
    /// a newer build's format is unknown, a GET this build does not serve.
    SpaceBlobFormat {
        RAW = 0,
    }
);

/// Half-open BLAKE3 chunk interval. `None` means an unbounded final end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SpaceBlobChunkRange {
    pub start_chunk: u64,
    pub end_chunk_exclusive: Option<u64>,
}

impl SpaceBlobChunkRange {
    pub fn new(
        start_chunk: u64,
        end_chunk_exclusive: Option<u64>,
    ) -> Result<Self, SpaceBlobGetIntentShapeError> {
        let range = Self {
            start_chunk,
            end_chunk_exclusive,
        };
        range.validate_shape()?;
        Ok(range)
    }

    fn validate_shape(self) -> Result<(), SpaceBlobGetIntentShapeError> {
        if self
            .end_chunk_exclusive
            .is_some_and(|end| end <= self.start_chunk)
        {
            return Err(SpaceBlobGetIntentShapeError::EmptyInterval);
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for SpaceBlobChunkRange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            start_chunk: u64,
            end_chunk_exclusive: Option<u64>,
        }

        let repr = Repr::deserialize(deserializer)?;
        Self::new(repr.start_chunk, repr.end_chunk_exclusive).map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SpaceBlobGetIntentV1 {
    pub version: WireVersion,
    pub format: SpaceBlobFormat,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub chunk_ranges: SpaceBlobChunkRanges,
    pub ext: crate::codec::OpaqueExtensions,
}

impl<'de> Deserialize<'de> for SpaceBlobGetIntentV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            version: WireVersion,
            format: SpaceBlobFormat,
            ciphertext_blob_hash: CiphertextBlobHash,
            chunk_ranges: SpaceBlobChunkRanges,
            ext: crate::codec::OpaqueExtensions,
        }

        let repr = Repr::deserialize(deserializer)?;
        let intent = Self {
            ext: repr.ext,
            version: repr.version,
            format: repr.format,
            ciphertext_blob_hash: repr.ciphertext_blob_hash,
            chunk_ranges: repr.chunk_ranges,
        };
        // A newer build's format decodes, for the codec to report the intent as unknown.
        match intent.validate_shape() {
            Ok(()) | Err(SpaceBlobGetIntentShapeError::UnknownFormat(_)) => Ok(intent),
            Err(error) => Err(D::Error::custom(error)),
        }
    }
}

impl SpaceBlobGetIntentV1 {
    pub fn new(
        ciphertext_blob_hash: CiphertextBlobHash,
        chunk_ranges: Vec<SpaceBlobChunkRange>,
    ) -> Result<Self, SpaceBlobGetIntentShapeError> {
        let intent = Self {
            ext: Default::default(),
            version: WireVersion::new(),
            format: SpaceBlobFormat::RAW,
            ciphertext_blob_hash,
            chunk_ranges: SpaceBlobChunkRanges::new(chunk_ranges)?,
        };
        intent.validate_shape()?;
        Ok(intent)
    }

    pub fn validate_shape(&self) -> Result<(), SpaceBlobGetIntentShapeError> {
        if self.format != SpaceBlobFormat::RAW {
            return Err(SpaceBlobGetIntentShapeError::UnknownFormat(
                self.format.code(),
            ));
        }
        if self.ciphertext_blob_hash.as_bytes() == &[0; 32] {
            return Err(SpaceBlobGetIntentShapeError::ZeroHash);
        }
        validate_chunk_ranges(&self.chunk_ranges)
    }

    pub fn digest(&self) -> Result<SpaceBlobGetIntentDigest, CanonicalWireError> {
        let canonical = encode_canonical_body(self)?;
        Ok(SpaceBlobGetIntentDigest::from_bytes(blake3::derive_key(
            IdentifierDomain::SpaceBlobGetIntent.as_str(),
            &canonical,
        )))
    }
}

/// The shape rules of one GET's chunk ranges: at least one, each non-empty,
/// only the last unbounded, ascending and never overlapping or adjacent.
/// [`SpaceBlobGetIntentV1`] applies them to its own ranges; a scoped
/// attachment permit request names its ranges without a hash and applies the
/// same rules to them.
pub(crate) fn validate_chunk_ranges(
    ranges: &SpaceBlobChunkRanges,
) -> Result<(), SpaceBlobGetIntentShapeError> {
    let ranges = ranges.as_slice();
    if ranges.is_empty() {
        return Err(SpaceBlobGetIntentShapeError::EmptyRanges);
    }
    let mut previous_end = None;
    for (index, range) in ranges.iter().copied().enumerate() {
        range.validate_shape()?;
        if index + 1 != ranges.len() && range.end_chunk_exclusive.is_none() {
            return Err(SpaceBlobGetIntentShapeError::UnboundedIntervalNotFinal);
        }
        if let Some(end) = previous_end
            && range.start_chunk <= end
        {
            return Err(SpaceBlobGetIntentShapeError::NonCanonicalIntervals);
        }
        previous_end = range.end_chunk_exclusive;
    }
    Ok(())
}

impl private::Sealed for SpaceBlobGetIntentV1 {}
impl CanonicalBody for SpaceBlobGetIntentV1 {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "space-blob-get-intent-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SPACE_BLOB_GET_INTENT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SpaceBlobGetIntentV1::validate_shape(self).map_err(|error| match error {
            SpaceBlobGetIntentShapeError::UnknownFormat(code) => CanonicalShapeError::unknown(code),
            _ => CanonicalShapeError::new("invalid Space Blob GET intent"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpaceBlobGetIntentShapeError {
    #[error("Space Blob GET intent version is unsupported")]
    VersionMismatch,
    #[error("Space Blob GET intent format {0} is unknown to this build")]
    UnknownFormat(u16),
    #[error("Space Blob GET intent hash is zero")]
    ZeroHash,
    #[error("Space Blob GET intent has no chunk ranges")]
    EmptyRanges,
    #[error("Space Blob GET intent contains an empty chunk interval")]
    EmptyInterval,
    #[error("only the final Space Blob GET interval may be unbounded")]
    UnboundedIntervalNotFinal,
    #[error("Space Blob GET intervals are overlapping, adjacent, or unordered")]
    NonCanonicalIntervals,
    #[error(transparent)]
    Limit(#[from] LimitError),
}

#[cfg(test)]
mod tests {
    use crate::codec::decode_canonical_body;
    use crate::region_growth::encode_canonical_body;

    use super::*;

    #[derive(Serialize)]
    struct UncheckedRange {
        start_chunk: u64,
        end_chunk_exclusive: Option<u64>,
    }

    #[derive(Serialize)]
    struct UncheckedIntent {
        version: WireVersion,
        format: u8,
        ciphertext_blob_hash: CiphertextBlobHash,
        chunk_ranges: Vec<UncheckedRange>,
        ext: crate::codec::OpaqueExtensions,
    }

    fn range(start: u64, end: Option<u64>) -> SpaceBlobChunkRange {
        SpaceBlobChunkRange::new(start, end).unwrap()
    }

    #[test]
    fn intent_is_bounded_canonical_and_domain_digested() {
        let intent = SpaceBlobGetIntentV1::new(
            CiphertextBlobHash::from_bytes([7; 32]),
            vec![range(0, Some(2)), range(4, None)],
        )
        .unwrap();
        let encoded = encode_canonical_body(&intent).unwrap();
        assert_eq!(
            encoded,
            [
                1, 0, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
                7, 7, 7, 7, 7, 7, 2, 0, 1, 2, 4, 0,
            ]
        );
        assert_eq!(
            intent.digest().unwrap().into_bytes(),
            [
                223, 175, 109, 27, 93, 172, 245, 221, 50, 106, 203, 98, 222, 16, 48, 141, 135, 7,
                49, 51, 218, 109, 191, 235, 222, 97, 59, 148, 179, 8, 31, 94,
            ]
        );
    }

    #[test]
    fn intent_rejects_noncanonical_ranges() {
        let hash = CiphertextBlobHash::from_bytes([7; 32]);
        assert_eq!(
            SpaceBlobGetIntentV1::new(hash, vec![]).unwrap_err(),
            SpaceBlobGetIntentShapeError::EmptyRanges
        );
        assert_eq!(
            SpaceBlobChunkRange::new(2, Some(2)).unwrap_err(),
            SpaceBlobGetIntentShapeError::EmptyInterval
        );
        assert_eq!(
            SpaceBlobGetIntentV1::new(hash, vec![range(0, Some(2)), range(2, Some(3))])
                .unwrap_err(),
            SpaceBlobGetIntentShapeError::NonCanonicalIntervals
        );
        assert_eq!(
            SpaceBlobGetIntentV1::new(hash, vec![range(0, None), range(2, Some(3))]).unwrap_err(),
            SpaceBlobGetIntentShapeError::UnboundedIntervalNotFinal
        );
        let mut unsupported = UncheckedIntent {
            ext: Default::default(),
            version: WireVersion::new(),
            format: 1,
            ciphertext_blob_hash: hash,
            chunk_ranges: vec![UncheckedRange {
                start_chunk: 0,
                end_chunk_exclusive: None,
            }],
        };
        // A newer format decodes as unknown, never as a raw GET.
        let mut newer = postcard::to_allocvec(&unsupported).unwrap();
        assert_eq!(newer.pop(), Some(0), "the empty region is absent");
        assert!(matches!(
            decode_canonical_body::<SpaceBlobGetIntentV1>(&newer),
            Err(CanonicalWireError::Unknown(
                crate::codec::UnknownPart::Kind(1)
            ))
        ));
        unsupported.format = 0;
        assert!(
            postcard::from_bytes::<SpaceBlobGetIntentV1>(
                &postcard::to_allocvec(&unsupported).unwrap()
            )
            .is_ok()
        );
    }

    #[test]
    fn intent_rejects_interval_overflow_before_canonical_encoding() {
        let ranges = (0..=SPACE_BLOB_GET_INTERVALS)
            .map(|index| range((index * 2) as u64, Some((index * 2 + 1) as u64)))
            .collect();
        assert!(matches!(
            SpaceBlobGetIntentV1::new(CiphertextBlobHash::from_bytes([7; 32]), ranges),
            Err(SpaceBlobGetIntentShapeError::Limit(
                LimitError::Items { .. }
            ))
        ));

        let unchecked = UncheckedIntent {
            ext: Default::default(),
            version: WireVersion::new(),
            format: 0,
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([7; 32]),
            chunk_ranges: (0..=SPACE_BLOB_GET_INTERVALS)
                .map(|index| UncheckedRange {
                    start_chunk: (index * 2) as u64,
                    end_chunk_exclusive: Some((index * 2 + 1) as u64),
                })
                .collect(),
        };
        let bytes = postcard::to_allocvec(&unchecked).unwrap();
        assert!(postcard::from_bytes::<SpaceBlobGetIntentV1>(&bytes).is_err());
        assert!(matches!(
            decode_canonical_body::<SpaceBlobGetIntentV1>(&vec![
                0;
                SPACE_BLOB_GET_INTENT_BYTES + 1
            ]),
            Err(CanonicalWireError::BodyTooLarge { .. })
        ));
    }
}
