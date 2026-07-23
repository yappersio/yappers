use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    frame::FRAME_HEADER_LEN,
    governance::RootGovernanceEnvelope,
    hub_card_governance_bootstrap::{
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
    },
    ids::GovernanceOpId,
    manifest_authority::ManifestAuthorityCommitment,
    wire::WireVersion,
};

use super::{SenderAuthorityBundle, SenderAuthorityEvidenceSource, SenderAuthorityShapeError};

pub type SenderAuthorityPageEnvelopes =
    BoundedVec<RootGovernanceEnvelope, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES>;

pub trait SenderAuthorityClosure: std::fmt::Debug + Send + Sync {
    fn len(&self) -> usize;
    fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug)]
pub struct SenderAuthorityClosureSource {
    inner: Arc<dyn SenderAuthorityClosure>,
}

#[derive(Debug)]
struct ArcClosure {
    envelopes: Arc<[RootGovernanceEnvelope]>,
}

pub struct SenderAuthorityClosureIter<'a> {
    source: &'a SenderAuthorityClosureSource,
    front: usize,
    back: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderAuthorityPage {
    pub version: WireVersion,
    pub governance_evidence_ref: u8,
    pub commitment: ManifestAuthorityCommitment,
    pub page_index: u32,
    pub envelopes: SenderAuthorityPageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
}

#[derive(Debug)]
pub struct SenderAuthorityPagePlan {
    bundle_digest: [u8; 32],
    evidence: Vec<PlannedEvidence>,
}

pub struct SenderAuthorityPageCursor<'a> {
    plan: &'a SenderAuthorityPagePlan,
    evidence_index: usize,
    range_index: usize,
}

#[derive(Debug)]
struct PlannedEvidence {
    governance_evidence_ref: u8,
    commitment: ManifestAuthorityCommitment,
    closure: SenderAuthorityClosureSource,
    ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct SenderAuthorityPageSequence {
    expected: Vec<ExpectedEvidence>,
    position: usize,
    eof: bool,
}

#[derive(Clone, Debug)]
struct ExpectedEvidence {
    governance_evidence_ref: u8,
    commitment: ManifestAuthorityCommitment,
    next_page_index: u32,
    previous_operation: Option<GovernanceOpId>,
    operation_count: usize,
    closure_bytes: usize,
    complete: bool,
}

impl SenderAuthorityClosureSource {
    #[must_use]
    pub fn new(inner: Arc<dyn SenderAuthorityClosure>) -> Self {
        Self { inner }
    }

    #[must_use]
    pub fn from_arc(envelopes: Arc<[RootGovernanceEnvelope]>) -> Self {
        Self::new(Arc::new(ArcClosure { envelopes }))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    #[must_use]
    pub fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope> {
        self.inner.envelope(index)
    }

    #[must_use]
    pub fn iter(&self) -> SenderAuthorityClosureIter<'_> {
        SenderAuthorityClosureIter {
            source: self,
            front: 0,
            back: self.len(),
        }
    }

    #[must_use]
    pub fn shares_source_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl SenderAuthorityClosure for ArcClosure {
    fn len(&self) -> usize {
        self.envelopes.len()
    }

    fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope> {
        self.envelopes.get(index)
    }
}

impl<'a> Iterator for SenderAuthorityClosureIter<'a> {
    type Item = &'a RootGovernanceEnvelope;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        let envelope = self.source.envelope(self.front)?;
        self.front += 1;
        Some(envelope)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.back.saturating_sub(self.front);
        (remaining, Some(remaining))
    }
}

impl DoubleEndedIterator for SenderAuthorityClosureIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        self.source.envelope(self.back)
    }
}

impl ExactSizeIterator for SenderAuthorityClosureIter<'_> {}

impl SenderAuthorityPage {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if self.envelopes.is_empty()
            || self.envelopes.len() > self.commitment.operation_count as usize
            || self
                .envelopes
                .as_slice()
                .windows(2)
                .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
            || self.envelopes.as_slice().iter().any(|envelope| {
                envelope.unsigned.id_body.account_id != self.commitment.account_id
                    || envelope.validate_integrity().is_err()
            })
        {
            return Err(SenderAuthorityShapeError::InvalidPage);
        }
        let last = self
            .envelopes
            .as_slice()
            .last()
            .expect("validated sender authority page is non-empty")
            .unsigned
            .governance_op_id;
        if self.complete != self.next_cursor.is_none()
            || self.next_cursor.is_some_and(|cursor| cursor != last)
        {
            return Err(SenderAuthorityShapeError::InvalidPageCursor);
        }
        Ok(())
    }
}

impl SenderAuthorityPagePlan {
    pub(super) fn new(
        bundle: &SenderAuthorityBundle,
        sources: Vec<SenderAuthorityEvidenceSource>,
    ) -> Result<Self, SenderAuthorityShapeError> {
        let bundle_digest = page_plan_bundle_digest(bundle)?;
        let mut evidence = Vec::new();
        for (index, source) in sources.into_iter().enumerate() {
            let wire_evidence = &bundle.evidence.as_slice()[index];
            if wire_evidence.commitment != *source.commitment() {
                return Err(SenderAuthorityShapeError::CommitmentMismatch);
            }
            if !wire_evidence.requires_pages() {
                continue;
            }
            let governance_evidence_ref =
                u8::try_from(index).map_err(|_| SenderAuthorityShapeError::InvalidEvidenceCount)?;
            let ranges = page_ranges(
                governance_evidence_ref,
                &wire_evidence.commitment,
                &source.closure,
            )?;
            evidence.push(PlannedEvidence {
                governance_evidence_ref,
                commitment: wire_evidence.commitment.clone(),
                closure: source.closure,
                ranges,
            });
        }
        Ok(Self {
            bundle_digest,
            evidence,
        })
    }

    #[must_use]
    pub fn page_count(&self) -> usize {
        self.evidence.iter().map(|value| value.ranges.len()).sum()
    }

    #[must_use]
    pub fn retained_closure_count(&self) -> usize {
        self.evidence.len()
    }

    #[must_use]
    pub fn shares_closure_source(
        &self,
        governance_evidence_ref: u8,
        source: &SenderAuthorityClosureSource,
    ) -> bool {
        self.evidence.iter().any(|evidence| {
            evidence.governance_evidence_ref == governance_evidence_ref
                && evidence.closure.shares_source_with(source)
        })
    }

    pub fn for_each_page(
        &self,
        mut visitor: impl FnMut(&SenderAuthorityPage),
    ) -> Result<(), SenderAuthorityShapeError> {
        let mut cursor = self.cursor();
        while let Some(page) = cursor.next_page()? {
            visitor(&page);
        }
        Ok(())
    }

    #[must_use]
    pub fn cursor(&self) -> SenderAuthorityPageCursor<'_> {
        SenderAuthorityPageCursor {
            plan: self,
            evidence_index: 0,
            range_index: 0,
        }
    }

    pub fn validate_for_bundle(
        &self,
        bundle: &SenderAuthorityBundle,
    ) -> Result<(), SenderAuthorityShapeError> {
        bundle.validate_shape()?;
        if self.bundle_digest != page_plan_bundle_digest(bundle)? {
            return Err(SenderAuthorityShapeError::PagePlanMismatch);
        }
        let expected = bundle
            .evidence
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, evidence)| evidence.requires_pages());
        if expected.clone().count() != self.evidence.len() {
            return Err(SenderAuthorityShapeError::PagePlanMismatch);
        }
        for ((index, wire), planned) in expected.zip(&self.evidence) {
            if planned.governance_evidence_ref as usize != index
                || planned.commitment != wire.commitment
                || planned.ranges.is_empty()
                || planned.closure.len() != wire.commitment.operation_count as usize
            {
                return Err(SenderAuthorityShapeError::PagePlanMismatch);
            }
        }
        Ok(())
    }

    pub fn exact_framed_bytes(&self) -> Result<usize, SenderAuthorityShapeError> {
        let mut total = 0usize;
        for evidence in &self.evidence {
            for (page_index, range) in evidence.ranges.iter().enumerate() {
                let complete = page_index + 1 == evidence.ranges.len();
                let last = evidence
                    .closure
                    .envelope(range.end - 1)
                    .ok_or(SenderAuthorityShapeError::InvalidPage)?;
                let page = BorrowedSenderAuthorityPage {
                    version: WireVersion::new(),
                    governance_evidence_ref: evidence.governance_evidence_ref,
                    commitment: &evidence.commitment,
                    page_index: u32::try_from(page_index)
                        .map_err(|_| SenderAuthorityShapeError::ArithmeticOverflow)?,
                    envelopes: BorrowedClosureRange {
                        closure: &evidence.closure,
                        range: range.clone(),
                    },
                    next_cursor: (!complete).then_some(last.unsigned.governance_op_id),
                    complete,
                };
                let body_bytes = postcard::experimental::serialized_size(&page)
                    .map_err(|_| SenderAuthorityShapeError::InvalidPage)?;
                total = total
                    .checked_add(FRAME_HEADER_LEN)
                    .and_then(|value| value.checked_add(body_bytes))
                    .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
            }
        }
        Ok(total)
    }
}

impl SenderAuthorityPageCursor<'_> {
    pub fn next_page(&mut self) -> Result<Option<SenderAuthorityPage>, SenderAuthorityShapeError> {
        let Some(evidence) = self.plan.evidence.get(self.evidence_index) else {
            return Ok(None);
        };
        let range = evidence
            .ranges
            .get(self.range_index)
            .expect("planned authority evidence has at least one page");
        let complete = self.range_index + 1 == evidence.ranges.len();
        let page_envelopes: Vec<RootGovernanceEnvelope> = range
            .clone()
            .map(|index| {
                evidence
                    .closure
                    .envelope(index)
                    .expect("planned authority closure index remains valid")
                    .clone()
            })
            .collect();
        let page = SenderAuthorityPage {
            version: WireVersion::new(),
            governance_evidence_ref: evidence.governance_evidence_ref,
            commitment: evidence.commitment.clone(),
            page_index: u32::try_from(self.range_index)
                .map_err(|_| SenderAuthorityShapeError::InvalidPageSequence)?,
            next_cursor: (!complete).then(|| {
                page_envelopes
                    .last()
                    .expect("planned authority page is non-empty")
                    .unsigned
                    .governance_op_id
            }),
            envelopes: SenderAuthorityPageEnvelopes::new(page_envelopes)
                .map_err(|_| SenderAuthorityShapeError::InvalidPage)?,
            complete,
        };
        page.validate_shape()?;

        if complete {
            self.evidence_index += 1;
            self.range_index = 0;
        } else {
            self.range_index += 1;
        }
        Ok(Some(page))
    }
}

impl SenderAuthorityPageSequence {
    pub fn new(bundle: &SenderAuthorityBundle) -> Result<Self, SenderAuthorityShapeError> {
        bundle.validate_shape()?;
        let expected = bundle
            .evidence
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, evidence)| evidence.requires_pages())
            .map(|(index, evidence)| {
                Ok(ExpectedEvidence {
                    governance_evidence_ref: u8::try_from(index)
                        .map_err(|_| SenderAuthorityShapeError::InvalidEvidenceCount)?,
                    commitment: evidence.commitment.clone(),
                    next_page_index: 0,
                    previous_operation: None,
                    operation_count: 0,
                    closure_bytes: 0,
                    complete: false,
                })
            })
            .collect::<Result<Vec<_>, SenderAuthorityShapeError>>()?;
        Ok(Self {
            expected,
            position: 0,
            eof: false,
        })
    }

    pub fn accept_page(
        &mut self,
        page: &SenderAuthorityPage,
    ) -> Result<(), SenderAuthorityShapeError> {
        let mut candidate = self.clone();
        candidate.accept_page_inner(page)?;
        *self = candidate;
        Ok(())
    }

    fn accept_page_inner(
        &mut self,
        page: &SenderAuthorityPage,
    ) -> Result<(), SenderAuthorityShapeError> {
        if self.eof {
            return Err(SenderAuthorityShapeError::InvalidPageSequence);
        }
        page.validate_shape()?;
        encode_canonical_body(page).map_err(|_| SenderAuthorityShapeError::InvalidPage)?;
        let expected = self
            .expected
            .get_mut(self.position)
            .ok_or(SenderAuthorityShapeError::InvalidPageSequence)?;
        if expected.complete
            || page.governance_evidence_ref != expected.governance_evidence_ref
            || page.commitment != expected.commitment
            || page.page_index != expected.next_page_index
        {
            return Err(SenderAuthorityShapeError::InvalidPageSequence);
        }
        let first = page
            .envelopes
            .as_slice()
            .first()
            .expect("validated page is non-empty")
            .unsigned
            .governance_op_id;
        if expected
            .previous_operation
            .is_some_and(|previous| previous >= first)
        {
            return Err(SenderAuthorityShapeError::InvalidPageCursor);
        }
        let page_bytes = page
            .envelopes
            .as_slice()
            .iter()
            .try_fold(0usize, |total, envelope| {
                total
                    .checked_add(
                        encode_canonical_body(envelope)
                            .map_err(|_| SenderAuthorityShapeError::InvalidPage)?
                            .len(),
                    )
                    .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)
            })?;
        expected.operation_count = expected
            .operation_count
            .checked_add(page.envelopes.len())
            .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
        expected.closure_bytes = expected
            .closure_bytes
            .checked_add(page_bytes)
            .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
        if expected.operation_count > expected.commitment.operation_count as usize
            || expected.closure_bytes > expected.commitment.aggregate_closure_byte_count as usize
        {
            return Err(SenderAuthorityShapeError::InvalidPageSequence);
        }
        expected.previous_operation = page
            .envelopes
            .as_slice()
            .last()
            .map(|value| value.unsigned.governance_op_id);
        expected.next_page_index = expected
            .next_page_index
            .checked_add(1)
            .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
        if page.complete {
            if expected.operation_count != expected.commitment.operation_count as usize
                || expected.closure_bytes
                    != expected.commitment.aggregate_closure_byte_count as usize
            {
                return Err(SenderAuthorityShapeError::InvalidPageSequence);
            }
            expected.complete = true;
            self.position += 1;
        }
        Ok(())
    }

    pub fn accept_eof(&mut self) -> Result<(), SenderAuthorityShapeError> {
        if self.eof || self.position != self.expected.len() {
            return Err(SenderAuthorityShapeError::InvalidEof);
        }
        self.eof = true;
        Ok(())
    }

    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.eof
    }
}

impl SenderAuthorityBundle {
    pub fn admitted_page_framed_bytes(&self) -> Result<usize, SenderAuthorityShapeError> {
        self.validate_shape()?;
        self.evidence
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, evidence)| evidence.requires_pages())
            .try_fold(0usize, |total, (index, evidence)| {
                let metadata = SenderAuthorityPageMetadataAllowance {
                    version: WireVersion::new(),
                    governance_evidence_ref: u8::try_from(index)
                        .map_err(|_| SenderAuthorityShapeError::ArithmeticOverflow)?,
                    commitment: &evidence.commitment,
                    page_index: u32::MAX,
                    envelopes: MaximumEnvelopeSequence,
                    next_cursor: Some(GovernanceOpId::from_bytes([u8::MAX; 32])),
                    complete: false,
                };
                let metadata_bytes = postcard::experimental::serialized_size(&metadata)
                    .map_err(|_| SenderAuthorityShapeError::InvalidPage)?;
                let page_overhead = FRAME_HEADER_LEN
                    .checked_add(metadata_bytes)
                    .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
                let framing = page_overhead
                    .checked_mul(evidence.commitment.operation_count as usize)
                    .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
                total
                    .checked_add(framing)
                    .and_then(|value| {
                        value.checked_add(evidence.commitment.aggregate_closure_byte_count as usize)
                    })
                    .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)
            })
    }
}

#[derive(Serialize)]
struct BorrowedSenderAuthorityPage<'a> {
    version: WireVersion,
    governance_evidence_ref: u8,
    commitment: &'a ManifestAuthorityCommitment,
    page_index: u32,
    envelopes: BorrowedClosureRange<'a>,
    next_cursor: Option<GovernanceOpId>,
    complete: bool,
}

struct BorrowedClosureRange<'a> {
    closure: &'a SenderAuthorityClosureSource,
    range: Range<usize>,
}

#[derive(Serialize)]
struct SenderAuthorityPageMetadataAllowance<'a> {
    version: WireVersion,
    governance_evidence_ref: u8,
    commitment: &'a ManifestAuthorityCommitment,
    page_index: u32,
    envelopes: MaximumEnvelopeSequence,
    next_cursor: Option<GovernanceOpId>,
    complete: bool,
}

struct MaximumEnvelopeSequence;

impl Serialize for MaximumEnvelopeSequence {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeSeq;

        serializer
            .serialize_seq(Some(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES))?
            .end()
    }
}

impl Serialize for BorrowedClosureRange<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeSeq;

        let mut sequence = serializer.serialize_seq(Some(self.range.len()))?;
        for index in self.range.clone() {
            sequence.serialize_element(
                self.closure
                    .envelope(index)
                    .expect("borrowed closure range remains valid"),
            )?;
        }
        sequence.end()
    }
}

fn page_ranges(
    evidence_ref: u8,
    commitment: &ManifestAuthorityCommitment,
    closure: &SenderAuthorityClosureSource,
) -> Result<Vec<Range<usize>>, SenderAuthorityShapeError> {
    if closure.len() != commitment.operation_count as usize {
        return Err(SenderAuthorityShapeError::CommitmentMismatch);
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < closure.len() {
        let maximum = (start + MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES).min(closure.len());
        let page_index = u32::try_from(ranges.len())
            .map_err(|_| SenderAuthorityShapeError::InvalidPageSequence)?;
        let mut low = start + 1;
        let mut high = maximum;
        let mut selected = None;
        while low <= high {
            let end = low + (high - low) / 2;
            let complete = end == closure.len();
            let last = closure
                .envelope(end - 1)
                .ok_or(SenderAuthorityShapeError::InvalidPage)?;
            let candidate = BorrowedSenderAuthorityPage {
                version: WireVersion::new(),
                governance_evidence_ref: evidence_ref,
                commitment,
                page_index,
                envelopes: BorrowedClosureRange {
                    closure,
                    range: start..end,
                },
                next_cursor: (!complete).then_some(last.unsigned.governance_op_id),
                complete,
            };
            let size = postcard::experimental::serialized_size(&candidate)
                .map_err(|_| SenderAuthorityShapeError::InvalidPage)?;
            if size <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES {
                selected = Some(end);
                low = end + 1;
            } else {
                high = end - 1;
            }
        }
        let end = selected.ok_or(SenderAuthorityShapeError::InvalidPage)?;
        ranges.push(start..end);
        start = end;
    }
    Ok(ranges)
}

fn page_plan_bundle_digest(
    bundle: &SenderAuthorityBundle,
) -> Result<[u8; 32], SenderAuthorityShapeError> {
    let bytes =
        encode_canonical_body(bundle).map_err(|_| SenderAuthorityShapeError::PagePlanMismatch)?;
    Ok(blake3::derive_key(
        "hub.sender-authority-page-plan.v1",
        &bytes,
    ))
}
