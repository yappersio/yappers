use std::ops::Range;

use hub_core::{
    ids::CiphertextBlobHash,
    space_blob_get::{
        SPACE_BLOB_GET_INTERVALS, SpaceBlobChunkRange, SpaceBlobGetIntentShapeError,
        SpaceBlobGetIntentV1,
    },
};
use iroh_blobs::protocol::{ChunkRanges, ChunkRangesExt, GetRequest, Request};

/// One BLAKE3 chunk, the unit a GET's ranges count in.
const CHUNK_BYTES: u64 = 1_024;
/// A span boundary is a whole chunk group: 16 BLAKE3 chunks.
const SPAN_ALIGN_CHUNKS: u64 = 16;

/// One exact, bounded raw-blob GET prepared for Hub preflight and execution.
///
/// The Iroh request remains private so callers cannot change what a preflight
/// authorizes after receiving its intent.
pub struct PreparedSpaceBlobGet {
    request: GetRequest,
    intent: SpaceBlobGetIntentV1,
}

impl PreparedSpaceBlobGet {
    #[must_use]
    pub const fn intent(&self) -> &SpaceBlobGetIntentV1 {
        &self.intent
    }

    pub(crate) fn into_request(self) -> GetRequest {
        self.request
    }
}

impl std::fmt::Debug for PreparedSpaceBlobGet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PreparedSpaceBlobGet([REDACTED])")
    }
}

/// Restricts one raw-root Iroh request to Hub's canonical 64-range maximum.
///
/// When a partial local blob has more missing intervals, this deterministically
/// selects its first 64 intervals. A later planning pass produces the next GET.
pub fn prepare_space_blob_get(
    request: GetRequest,
) -> Result<PreparedSpaceBlobGet, SpaceBlobRequestTranslationError> {
    if request.ranges.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }
    let Some((sequence_offset, ranges)) = request.ranges.as_single() else {
        return Err(SpaceBlobRequestTranslationError::HashSequence);
    };
    if sequence_offset != 0 {
        return Err(SpaceBlobRequestTranslationError::NonRootSequenceItem);
    }

    let boundaries = ranges.boundaries();
    if boundaries.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }

    let mut capped = ChunkRanges::empty();
    for boundary_pair in boundaries.chunks(2).take(SPACE_BLOB_GET_INTERVALS) {
        capped |= match boundary_pair {
            [start, end] => ChunkRanges::chunks(start.0..end.0),
            [start] => ChunkRanges::chunks(start.0..),
            _ => unreachable!("range boundaries are grouped in pairs"),
        };
    }
    let request = GetRequest::blob_ranges(request.hash, capped);
    let intent = translate_space_blob_get(&request)?;
    Ok(PreparedSpaceBlobGet { request, intent })
}

/// Splits one raw-root missing-data request into GETs of one window each
/// (P-ATTACHMENT-SWARM): window `k` asks for the missing data among chunks
/// `k * window_chunks .. (k + 1) * window_chunks` of a blob of `size_chunks`
/// BLAKE3 chunks, the last window ending at the expected final chunk. Windows
/// with nothing missing are left out. Each part is its own GET under its own
/// preflight intent, so several holders can serve one blob at once.
pub fn split_space_blob_get(
    request: GetRequest,
    size_chunks: u64,
    window_chunks: u64,
) -> Result<Vec<PreparedSpaceBlobGet>, SpaceBlobRequestTranslationError> {
    if request.ranges.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }
    let Some((sequence_offset, missing)) = request.ranges.as_single() else {
        return Err(SpaceBlobRequestTranslationError::HashSequence);
    };
    if sequence_offset != 0 {
        return Err(SpaceBlobRequestTranslationError::NonRootSequenceItem);
    }
    let window_chunks = window_chunks.max(1);
    let windows = size_chunks.div_ceil(window_chunks).max(1);
    let mut parts = Vec::new();
    for window in 0..windows {
        let start = window * window_chunks;
        let bounds =
            ChunkRanges::chunks(start..start.saturating_add(window_chunks).min(size_chunks));
        let part = missing & &bounds;
        if part.is_empty() {
            continue;
        }
        parts.push(prepare_space_blob_get(GetRequest::blob_ranges(
            request.hash,
            part,
        ))?);
    }
    if parts.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }
    Ok(parts)
}

/// Selects the next span of `missing` in file order (P7 5.1): at most
/// `span_bytes` and [`SPACE_BLOB_GET_INTERVALS`] intervals, chunk-group
/// aligned except at the end of the file. `None` when nothing is missing.
/// Returns the request ranges and the byte ranges they cover.
pub(crate) fn select_space_blob_span(
    missing: &ChunkRanges,
    size_bytes: u64,
    span_bytes: u64,
) -> Option<(ChunkRanges, Vec<Range<u64>>)> {
    if size_bytes == 0 || missing.is_empty() {
        return None;
    }
    let mut selected = ChunkRanges::empty();
    let mut spans = Vec::new();
    let mut remaining = span_bytes.max(SPAN_ALIGN_CHUNKS * CHUNK_BYTES);
    let mut intervals = 0_usize;
    for pair in missing.boundaries().chunks(2) {
        let start_chunk = pair[0].0;
        let end_chunk = pair.get(1).map_or(u64::MAX, |end| end.0);
        let start = start_chunk.saturating_mul(CHUNK_BYTES);
        if start >= size_bytes {
            break;
        }
        let range_end = end_chunk.saturating_mul(CHUNK_BYTES).min(size_bytes);
        if range_end <= start {
            continue;
        }
        let mut end = start.saturating_add(remaining).min(range_end);
        if end < range_end {
            // A span boundary is one chunk group, except at the end of the blob.
            end = end / (SPAN_ALIGN_CHUNKS * CHUNK_BYTES) * (SPAN_ALIGN_CHUNKS * CHUNK_BYTES);
        }
        if end <= start {
            break;
        }
        selected |= ChunkRanges::chunks(start / CHUNK_BYTES..end.div_ceil(CHUNK_BYTES));
        spans.push(start..end);
        remaining = remaining.saturating_sub(end - start);
        intervals += 1;
        if remaining < SPAN_ALIGN_CHUNKS * CHUNK_BYTES || intervals >= SPACE_BLOB_GET_INTERVALS {
            break;
        }
    }
    (!selected.is_empty()).then_some((selected, spans))
}

/// Converts one decoded Iroh Blobs request into Hub's canonical raw-blob intent.
pub fn translate_space_blob_get_request(
    request: &Request,
) -> Result<SpaceBlobGetIntentV1, SpaceBlobRequestTranslationError> {
    let Request::Get(request) = request else {
        return Err(SpaceBlobRequestTranslationError::UnsupportedRequest);
    };
    translate_space_blob_get(request)
}

/// Converts one decoded Iroh Blobs GET into Hub's canonical raw-blob intent.
pub fn translate_space_blob_get(
    request: &GetRequest,
) -> Result<SpaceBlobGetIntentV1, SpaceBlobRequestTranslationError> {
    if request.ranges.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }
    let Some((sequence_offset, ranges)) = request.ranges.as_single() else {
        return Err(SpaceBlobRequestTranslationError::HashSequence);
    };
    if sequence_offset != 0 {
        return Err(SpaceBlobRequestTranslationError::NonRootSequenceItem);
    }

    let boundaries = ranges.boundaries();
    if boundaries.is_empty() {
        return Err(SpaceBlobRequestTranslationError::EmptyRanges);
    }
    let range_count = boundaries.len().div_ceil(2);
    if range_count > SPACE_BLOB_GET_INTERVALS {
        return Err(SpaceBlobRequestTranslationError::TooManyRanges);
    }

    let mut translated = Vec::with_capacity(range_count);
    let mut pairs = boundaries.chunks_exact(2);
    for pair in &mut pairs {
        translated.push(SpaceBlobChunkRange::new(pair[0].0, Some(pair[1].0))?);
    }
    if let [start] = pairs.remainder() {
        translated.push(SpaceBlobChunkRange::new(start.0, None)?);
    }

    Ok(SpaceBlobGetIntentV1::new(
        CiphertextBlobHash::from_bytes(*request.hash.as_bytes()),
        translated,
    )?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpaceBlobRequestTranslationError {
    #[error("Iroh Blobs request type is not a GET")]
    UnsupportedRequest,
    #[error("Iroh Blobs GET addresses a hash sequence")]
    HashSequence,
    #[error("Iroh Blobs GET addresses a non-root sequence item")]
    NonRootSequenceItem,
    #[error("Iroh Blobs GET has no chunk ranges")]
    EmptyRanges,
    #[error("Iroh Blobs GET exceeds Hub's chunk-range limit")]
    TooManyRanges,
    #[error(transparent)]
    InvalidIntent(#[from] SpaceBlobGetIntentShapeError),
}

#[cfg(test)]
mod tests {
    use hub_core::space_blob_get::SpaceBlobChunkRange;
    use iroh_blobs::{
        Hash,
        protocol::{
            ChunkRanges, ChunkRangesExt, ChunkRangesSeq, GetManyRequest, GetRequest,
            ObserveRequest, PushRequest, Request,
        },
    };

    use super::*;

    fn hash() -> Hash {
        [7; 32].into()
    }

    fn range(start: u64, end: Option<u64>) -> SpaceBlobChunkRange {
        SpaceBlobChunkRange::new(start, end).unwrap()
    }

    #[test]
    fn translates_full_raw_blob_and_stable_digest() {
        let intent =
            translate_space_blob_get_request(&Request::Get(GetRequest::blob(hash()))).unwrap();

        assert_eq!(intent.chunk_ranges.as_slice(), &[range(0, None)]);
        assert_eq!(intent.ciphertext_blob_hash.as_bytes(), &[7; 32]);
        assert_eq!(
            intent.digest().unwrap().into_bytes(),
            [
                6, 215, 181, 60, 40, 80, 209, 3, 242, 230, 138, 227, 105, 36, 1, 20, 60, 8, 27,
                105, 110, 226, 147, 58, 157, 28, 214, 235, 214, 183, 207, 252,
            ]
        );
    }

    #[test]
    fn translates_normalized_bounded_and_unbounded_ranges() {
        let ranges =
            ChunkRanges::chunks(2..5) | ChunkRanges::chunks(8..13) | ChunkRanges::chunks(20..);
        let request = Request::Get(GetRequest::blob_ranges(hash(), ranges));

        let intent = translate_space_blob_get_request(&request).unwrap();

        assert_eq!(
            intent.chunk_ranges.as_slice(),
            &[range(2, Some(5)), range(8, Some(13)), range(20, None)]
        );
    }

    #[test]
    fn rejects_hash_sequences_non_root_items_and_empty_ranges() {
        let hash_sequence = Request::Get(GetRequest::all(hash()));
        let non_root = Request::Get(
            GetRequest::builder()
                .offset(1, ChunkRanges::all())
                .build(hash()),
        );
        let empty = Request::Get(GetRequest::new(
            hash(),
            ChunkRangesSeq::from_ranges([ChunkRanges::empty()]),
        ));
        let empty_sequence = Request::Get(GetRequest::new(hash(), ChunkRangesSeq::empty()));

        assert_eq!(
            translate_space_blob_get_request(&hash_sequence),
            Err(SpaceBlobRequestTranslationError::HashSequence)
        );
        assert_eq!(
            translate_space_blob_get_request(&non_root),
            Err(SpaceBlobRequestTranslationError::NonRootSequenceItem)
        );
        assert_eq!(
            translate_space_blob_get_request(&empty),
            Err(SpaceBlobRequestTranslationError::EmptyRanges)
        );
        assert_eq!(
            translate_space_blob_get_request(&empty_sequence),
            Err(SpaceBlobRequestTranslationError::EmptyRanges)
        );
    }

    /// P-ATTACHMENT-SWARM: a missing blob splits into one GET per window,
    /// the last one bounded by the expected size; a partly held blob asks only for what is
    /// missing in each window, and a window it holds whole is left out.
    #[test]
    fn splitting_asks_each_window_for_its_missing_chunks() {
        let whole = split_space_blob_get(GetRequest::blob(hash()), 600, 256).unwrap();
        let intents: Vec<_> = whole
            .iter()
            .map(|part| part.intent().chunk_ranges.as_slice().to_vec())
            .collect();
        assert_eq!(
            intents,
            [
                vec![range(0, Some(256))],
                vec![range(256, Some(512))],
                vec![range(512, Some(600))],
            ]
        );

        let missing = ChunkRanges::chunks(100..300) | ChunkRanges::chunks(520..);
        let partial =
            split_space_blob_get(GetRequest::blob_ranges(hash(), missing), 600, 256).unwrap();
        let intents: Vec<_> = partial
            .iter()
            .map(|part| part.intent().chunk_ranges.as_slice().to_vec())
            .collect();
        assert_eq!(
            intents,
            [
                vec![range(100, Some(256))],
                vec![range(256, Some(300))],
                vec![range(520, Some(600))],
            ]
        );

        // One window: a small blob is one GET.
        let small = split_space_blob_get(GetRequest::blob(hash()), 3, 256).unwrap();
        assert_eq!(small.len(), 1);
        assert_eq!(
            small[0].intent().chunk_ranges.as_slice(),
            &[range(0, Some(3))]
        );
    }

    /// P7 5.1: spans come in file order, are chunk-group aligned, never
    /// exceed the byte size or 64 intervals, and their union is the missing
    /// data; a holey partial packs many holes into one span.
    #[test]
    fn spans_are_ordered_aligned_bounded_and_cover_the_missing_data() {
        let mib = 1024 * 1024;
        let whole = ChunkRanges::all();
        let (selected, spans) = select_space_blob_span(&whole, 100 * mib, mib).unwrap();
        assert_eq!(spans, vec![0..mib]);
        assert_eq!(selected.boundaries().len(), 2);

        // The second span starts where the first ended.
        let rest = whole - &selected;
        let (_, second) = select_space_blob_span(&rest, 100 * mib, mib).unwrap();
        assert_eq!(second, vec![mib..2 * mib]);

        // A partial span is aligned down to 16 KiB unless it ends the file.
        let odd = ChunkRanges::chunks(0..(mib + 5_000).div_ceil(CHUNK_BYTES));
        let (_, spans) = select_space_blob_span(&odd, mib + 5_000, mib).unwrap();
        assert_eq!(spans, vec![0..mib]);
        let rest = odd.clone() - &select_space_blob_span(&odd, mib + 5_000, mib).unwrap().0;
        let (_, tail) = select_space_blob_span(&rest, mib + 5_000, mib).unwrap();
        assert_eq!(tail.last().unwrap().end, mib + 5_000);

        // Sixty-four one-chunk holes fit in one span; the sixty-fifth waits.
        let holes = (0..65).fold(ChunkRanges::empty(), |ranges, index| {
            ranges | ChunkRanges::chunks(index * 2..index * 2 + 1)
        });
        let (selected, spans) = select_space_blob_span(&holes, 10 * mib, 10 * mib).unwrap();
        assert_eq!(selected.boundaries().len(), 2 * SPACE_BLOB_GET_INTERVALS);
        assert_eq!(spans.len(), SPACE_BLOB_GET_INTERVALS);
        assert_eq!(spans[0].start, 0);
        assert_eq!(
            spans.last().unwrap().end,
            2 * (SPACE_BLOB_GET_INTERVALS as u64 - 1) * CHUNK_BYTES + CHUNK_BYTES
        );
    }

    #[test]
    fn rejects_non_get_request_types() {
        let ranges = ChunkRangesSeq::from_ranges([ChunkRanges::all()]);
        let requests = [
            Request::Observe(ObserveRequest::new(hash())),
            Request::Slot2,
            Request::Slot3,
            Request::Slot4,
            Request::Slot5,
            Request::Slot6,
            Request::Slot7,
            Request::Push(PushRequest::new(hash(), ranges.clone())),
            Request::GetMany(GetManyRequest::new(vec![hash()], ranges)),
        ];

        for request in requests {
            assert_eq!(
                translate_space_blob_get_request(&request),
                Err(SpaceBlobRequestTranslationError::UnsupportedRequest)
            );
        }
    }

    #[test]
    fn rejects_more_than_sixty_four_ranges() {
        let ranges = (0..65).fold(ChunkRanges::empty(), |ranges, index| {
            ranges | ChunkRanges::chunks(index * 2..index * 2 + 1)
        });
        let request = Request::Get(GetRequest::blob_ranges(hash(), ranges));

        assert_eq!(
            translate_space_blob_get_request(&request),
            Err(SpaceBlobRequestTranslationError::TooManyRanges)
        );
    }

    #[test]
    fn preparation_caps_to_first_sixty_four_ranges_and_preserves_exact_intent() {
        let ranges = (0..65).fold(ChunkRanges::empty(), |ranges, index| {
            ranges | ChunkRanges::chunks(index * 2..index * 2 + 1)
        });
        let prepared = prepare_space_blob_get(GetRequest::blob_ranges(hash(), ranges)).unwrap();

        assert_eq!(
            prepared.intent().chunk_ranges.len(),
            SPACE_BLOB_GET_INTERVALS
        );
        assert_eq!(
            prepared.intent().chunk_ranges.as_slice()[0],
            range(0, Some(1))
        );
        assert_eq!(
            prepared.intent().chunk_ranges.as_slice()[SPACE_BLOB_GET_INTERVALS - 1],
            range(126, Some(127))
        );
        let intent = prepared.intent().clone();
        assert_eq!(
            translate_space_blob_get(&prepared.into_request()).unwrap(),
            intent
        );
    }

    #[test]
    fn accepts_exactly_sixty_four_ranges() {
        let ranges = (0..SPACE_BLOB_GET_INTERVALS as u64)
            .fold(ChunkRanges::empty(), |ranges, index| {
                ranges | ChunkRanges::chunks(index * 2..index * 2 + 1)
            });
        let request = Request::Get(GetRequest::blob_ranges(hash(), ranges));

        let intent = translate_space_blob_get_request(&request).unwrap();

        assert_eq!(intent.chunk_ranges.len(), SPACE_BLOB_GET_INTERVALS);
    }

    #[test]
    fn preserves_largest_constructible_chunk_boundary() {
        let request = Request::Get(GetRequest::blob_ranges(
            hash(),
            ChunkRanges::chunks(u64::MAX..),
        ));

        let intent = translate_space_blob_get_request(&request).unwrap();

        assert_eq!(intent.chunk_ranges.as_slice(), &[range(u64::MAX, None)]);
    }
}
