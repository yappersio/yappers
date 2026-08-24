use std::{ops::Range, sync::Arc};

use crate::{
    codec::encode_canonical_body, frame::FRAME_HEADER_LEN, governance::RootGovernanceEnvelope,
    ids::GovernanceOpId, manifest_authority::ManifestAuthorityCommitment,
    manifest_authority_closure::ManifestAuthorityClosureSource, wire::WireVersion,
};

use super::{
    ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPage,
    ArtifactAuthorityPageEnvelopes, ArtifactAuthorityShapeError, ArtifactSubject,
    FinalizedArtifactAuthorityEvidence, inline_closure_for,
};
use crate::limits::{ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, ARTIFACT_AUTHORITY_PAGE_OPERATIONS};

#[derive(Debug)]
pub struct ArtifactAuthorityPagePlan {
    carrier_digest: [u8; 32],
    subject: ArtifactSubject,
    evidence: Vec<PlannedEvidence>,
}

pub struct ArtifactAuthorityPageCursor<'a> {
    plan: &'a ArtifactAuthorityPagePlan,
    evidence_index: usize,
    range_index: usize,
}

#[derive(Debug)]
struct PlannedEvidence {
    evidence_ref: u8,
    commitment: ManifestAuthorityCommitment,
    closure: ManifestAuthorityClosureSource,
    ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct ArtifactAuthorityPageSequence {
    subject: super::ArtifactSubject,
    carrier_digest: [u8; 32],
    closures: Vec<Option<ManifestAuthorityClosureSource>>,
    expected: Vec<ExpectedEvidence>,
    position: usize,
    eof: bool,
}

#[derive(Clone, Debug)]
struct ExpectedEvidence {
    evidence_ref: u8,
    commitment: ManifestAuthorityCommitment,
    next_page_index: u32,
    previous_operation: Option<GovernanceOpId>,
    closure: Vec<RootGovernanceEnvelope>,
    closure_bytes: usize,
    complete: bool,
}

impl ArtifactAuthorityPagePlan {
    /// Builds proofless pages from trusted sender-side evidence sources.
    pub fn from_evidence_sources(
        carrier: &ArtifactAuthorityCarrier,
        sources: Vec<ArtifactAuthorityEvidenceSource>,
    ) -> Result<Self, ArtifactAuthorityShapeError> {
        carrier.validate_shape()?;
        if sources.iter().any(|source| {
            !carrier
                .evidence
                .as_slice()
                .iter()
                .any(|evidence| evidence.commitment == *source.commitment())
        }) {
            return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
        }
        Self::new(carrier, sources)
    }

    pub(super) fn new(
        carrier: &ArtifactAuthorityCarrier,
        sources: Vec<ArtifactAuthorityEvidenceSource>,
    ) -> Result<Self, ArtifactAuthorityShapeError> {
        let carrier_digest = carrier_digest(carrier)?;
        let mut evidence = Vec::new();
        for (index, wire_evidence) in carrier.evidence.as_slice().iter().enumerate() {
            if !wire_evidence.requires_pages() {
                continue;
            }
            let source = sources
                .iter()
                .find(|source| source.commitment() == &wire_evidence.commitment)
                .ok_or(ArtifactAuthorityShapeError::CommitmentMismatch)?;
            let evidence_ref = u8::try_from(index)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)?;
            let ranges = page_ranges(
                carrier.subject,
                evidence_ref,
                &wire_evidence.commitment,
                source.closure(),
            )?;
            evidence.push(PlannedEvidence {
                evidence_ref,
                commitment: wire_evidence.commitment.clone(),
                closure: source.closure().clone(),
                ranges,
            });
        }
        Ok(Self {
            carrier_digest,
            subject: carrier.subject,
            evidence,
        })
    }

    /// Rebuilds proofless pages from carrier-bound finalized evidence.
    pub fn from_finalized_evidence(
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<Self, ArtifactAuthorityShapeError> {
        carrier.validate_shape()?;
        let carrier_digest = carrier_digest(carrier)?;
        let mut planned_evidence = Vec::new();
        for (index, wire_evidence) in carrier.evidence.as_slice().iter().enumerate() {
            let evidence_ref = u8::try_from(index)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)?;
            let closure = evidence.closure_for(carrier, evidence_ref)?.clone();
            if !wire_evidence.requires_pages() {
                continue;
            }
            let ranges = page_ranges(
                carrier.subject,
                evidence_ref,
                &wire_evidence.commitment,
                &closure,
            )?;
            planned_evidence.push(PlannedEvidence {
                evidence_ref,
                commitment: wire_evidence.commitment.clone(),
                closure,
                ranges,
            });
        }
        Ok(Self {
            carrier_digest,
            subject: carrier.subject,
            evidence: planned_evidence,
        })
    }

    #[must_use]
    pub fn page_count(&self) -> usize {
        self.evidence.iter().map(|item| item.ranges.len()).sum()
    }
    #[must_use]
    pub fn retained_closure_count(&self) -> usize {
        self.evidence.len()
    }
    #[must_use]
    pub fn shares_closure_source(
        &self,
        evidence_ref: u8,
        source: &ManifestAuthorityClosureSource,
    ) -> bool {
        self.evidence.iter().any(|planned| {
            planned.evidence_ref == evidence_ref && planned.closure.shares_source_with(source)
        })
    }
    #[must_use]
    pub fn cursor(&self) -> ArtifactAuthorityPageCursor<'_> {
        ArtifactAuthorityPageCursor {
            plan: self,
            evidence_index: 0,
            range_index: 0,
        }
    }

    pub fn validate_for_carrier(
        &self,
        carrier: &ArtifactAuthorityCarrier,
    ) -> Result<(), ArtifactAuthorityShapeError> {
        carrier.validate_shape()?;
        if self.carrier_digest != carrier_digest(carrier)? {
            return Err(ArtifactAuthorityShapeError::PagePlanMismatch);
        }
        let expected = carrier
            .evidence
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, item)| item.requires_pages());
        if expected.clone().count() != self.evidence.len() {
            return Err(ArtifactAuthorityShapeError::PagePlanMismatch);
        }
        for ((index, wire), planned) in expected.zip(&self.evidence) {
            if planned.evidence_ref as usize != index
                || planned.commitment != wire.commitment
                || planned.ranges.is_empty()
                || planned.closure.len() != wire.commitment.operation_count as usize
            {
                return Err(ArtifactAuthorityShapeError::PagePlanMismatch);
            }
        }
        Ok(())
    }

    pub fn for_each_page(
        &self,
        mut visitor: impl FnMut(&ArtifactAuthorityPage),
    ) -> Result<(), ArtifactAuthorityShapeError> {
        let mut cursor = self.cursor();
        while let Some(page) = cursor.next_page()? {
            visitor(&page);
        }
        Ok(())
    }

    pub fn exact_framed_bytes(&self) -> Result<usize, ArtifactAuthorityShapeError> {
        let mut total = 0usize;
        let mut cursor = self.cursor();
        while let Some(page) = cursor.next_page()? {
            let body = encode_canonical_body(&page)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidPage)?;
            total = total
                .checked_add(FRAME_HEADER_LEN)
                .and_then(|value| value.checked_add(body.len()))
                .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
        }
        Ok(total)
    }
}

impl ArtifactAuthorityPageCursor<'_> {
    pub fn next_page(
        &mut self,
    ) -> Result<Option<ArtifactAuthorityPage>, ArtifactAuthorityShapeError> {
        let Some(evidence) = self.plan.evidence.get(self.evidence_index) else {
            return Ok(None);
        };
        let range = evidence
            .ranges
            .get(self.range_index)
            .expect("planned evidence has pages");
        let complete = self.range_index + 1 == evidence.ranges.len();
        let envelopes = range
            .clone()
            .map(|index| {
                evidence
                    .closure
                    .envelope(index)
                    .expect("planned closure index remains valid")
                    .clone()
            })
            .collect();
        let last = evidence
            .closure
            .envelope(range.end - 1)
            .expect("planned page nonempty")
            .unsigned
            .governance_op_id;
        let page = ArtifactAuthorityPage {
            version: WireVersion::new(),
            subject: self.plan.subject,
            evidence_ref: evidence.evidence_ref,
            commitment: evidence.commitment.clone(),
            page_index: u32::try_from(self.range_index)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidPageSequence)?,
            envelopes: ArtifactAuthorityPageEnvelopes::new(envelopes)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidPage)?,
            next_cursor: (!complete).then_some(last),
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

impl ArtifactAuthorityPageSequence {
    pub fn new(carrier: &ArtifactAuthorityCarrier) -> Result<Self, ArtifactAuthorityShapeError> {
        carrier.validate_shape()?;
        let closures = carrier
            .evidence
            .as_slice()
            .iter()
            .map(|item| {
                item.inline_manifest_proof
                    .is_some()
                    .then(|| inline_closure_for(item))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        let expected = carrier
            .evidence
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(_, item)| item.requires_pages())
            .map(|(index, item)| {
                Ok(ExpectedEvidence {
                    evidence_ref: u8::try_from(index)
                        .map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)?,
                    commitment: item.commitment.clone(),
                    next_page_index: 0,
                    previous_operation: None,
                    closure: Vec::new(),
                    closure_bytes: 0,
                    complete: false,
                })
            })
            .collect::<Result<Vec<_>, ArtifactAuthorityShapeError>>()?;
        Ok(Self {
            subject: carrier.subject,
            carrier_digest: carrier_digest(carrier)?,
            closures,
            expected,
            position: 0,
            eof: false,
        })
    }

    pub fn accept_page(
        &mut self,
        page: &ArtifactAuthorityPage,
    ) -> Result<(), ArtifactAuthorityShapeError> {
        if self.eof {
            return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
        }
        page.validate_shape()?;
        if page.subject != self.subject {
            return Err(ArtifactAuthorityShapeError::SubjectMismatch);
        }
        let expected = self
            .expected
            .get_mut(self.position)
            .ok_or(ArtifactAuthorityShapeError::InvalidPageSequence)?;
        if expected.complete
            || page.evidence_ref != expected.evidence_ref
            || page.commitment != expected.commitment
            || page.page_index != expected.next_page_index
        {
            return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
        }
        let first = page
            .envelopes
            .as_slice()
            .first()
            .expect("validated page nonempty")
            .unsigned
            .governance_op_id;
        if expected
            .previous_operation
            .is_some_and(|previous| previous >= first)
        {
            return Err(ArtifactAuthorityShapeError::InvalidPageCursor);
        }
        let page_bytes = page
            .envelopes
            .as_slice()
            .iter()
            .try_fold(0usize, |total, envelope| {
                total
                    .checked_add(
                        encode_canonical_body(envelope)
                            .map_err(|_| ArtifactAuthorityShapeError::InvalidPage)?
                            .len(),
                    )
                    .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)
            })?;
        let closure_len = expected.closure.len();
        let closure_bytes = expected.closure_bytes;
        let previous_operation = expected.previous_operation;
        let next_page_index = expected.next_page_index;
        let updated_next_page_index = next_page_index
            .checked_add(1)
            .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
        expected.closure_bytes = closure_bytes
            .checked_add(page_bytes)
            .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
        if expected
            .closure
            .len()
            .checked_add(page.envelopes.len())
            .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?
            > expected.commitment.operation_count as usize
            || expected.closure_bytes > expected.commitment.aggregate_closure_byte_count as usize
        {
            expected.closure_bytes = closure_bytes;
            return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
        }
        expected
            .closure
            .extend(page.envelopes.as_slice().iter().cloned());
        expected.previous_operation = page
            .envelopes
            .as_slice()
            .last()
            .map(|value| value.unsigned.governance_op_id);
        expected.next_page_index = updated_next_page_index;
        if !page.complete
            && (expected.closure.len() == expected.commitment.operation_count as usize
                || expected.closure_bytes
                    == expected.commitment.aggregate_closure_byte_count as usize)
        {
            expected.closure.truncate(closure_len);
            expected.closure_bytes = closure_bytes;
            expected.previous_operation = previous_operation;
            expected.next_page_index = next_page_index;
            return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
        }
        if page.complete {
            if expected.closure.len() != expected.commitment.operation_count as usize
                || expected.closure_bytes
                    != expected.commitment.aggregate_closure_byte_count as usize
                || expected
                    .commitment
                    .validate_envelopes(&expected.closure)
                    .is_err()
            {
                expected.closure.truncate(closure_len);
                expected.closure_bytes = closure_bytes;
                expected.previous_operation = previous_operation;
                expected.next_page_index = next_page_index;
                return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
            }
            expected.complete = true;
            self.position += 1;
        }
        Ok(())
    }

    pub fn accept_eof(&mut self) -> Result<(), ArtifactAuthorityShapeError> {
        if self.eof || self.position != self.expected.len() {
            return Err(ArtifactAuthorityShapeError::InvalidEof);
        }
        self.eof = true;
        Ok(())
    }
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.eof
    }

    /// Whether every proofless evidence slot has accepted its terminal page.
    #[must_use]
    pub fn pages_complete(&self) -> bool {
        self.position == self.expected.len()
    }

    /// Consumes only an EOF-complete sequence into carrier-bound evidence.
    pub fn finalize(
        self,
    ) -> Result<FinalizedArtifactAuthorityEvidence, ArtifactAuthorityShapeError> {
        if !self.eof || self.position != self.expected.len() {
            return Err(ArtifactAuthorityShapeError::EvidenceNotFinalized);
        }
        let mut closures = self.closures;
        for expected in self.expected {
            let closure = ManifestAuthorityClosureSource::from_arc(Arc::from(expected.closure));
            let slot = closures
                .get_mut(expected.evidence_ref as usize)
                .ok_or(ArtifactAuthorityShapeError::InvalidEvidenceRef)?;
            if slot.replace(closure).is_some() {
                return Err(ArtifactAuthorityShapeError::InvalidPageSequence);
            }
        }
        let closures = closures
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(ArtifactAuthorityShapeError::EvidenceNotFinalized)?;
        Ok(FinalizedArtifactAuthorityEvidence {
            carrier_digest: self.carrier_digest,
            subject: self.subject,
            closures,
        })
    }
}

fn page_ranges(
    subject: ArtifactSubject,
    evidence_ref: u8,
    commitment: &ManifestAuthorityCommitment,
    closure: &ManifestAuthorityClosureSource,
) -> Result<Vec<Range<usize>>, ArtifactAuthorityShapeError> {
    if closure.len() != commitment.operation_count as usize {
        return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < closure.len() {
        let maximum = (start + ARTIFACT_AUTHORITY_PAGE_OPERATIONS).min(closure.len());
        let mut end = maximum;
        while end > start {
            let envelopes = (start..end)
                .map(|index| {
                    closure
                        .envelope(index)
                        .expect("closure range valid")
                        .clone()
                })
                .collect();
            let candidate = ArtifactAuthorityPage {
                version: WireVersion::new(),
                subject,
                evidence_ref,
                commitment: commitment.clone(),
                page_index: u32::try_from(ranges.len())
                    .map_err(|_| ArtifactAuthorityShapeError::InvalidPageSequence)?,
                envelopes: ArtifactAuthorityPageEnvelopes::new(envelopes)
                    .map_err(|_| ArtifactAuthorityShapeError::InvalidPage)?,
                next_cursor: (end != closure.len()).then_some(
                    closure
                        .envelope(end - 1)
                        .expect("range nonempty")
                        .unsigned
                        .governance_op_id,
                ),
                complete: end == closure.len(),
            };
            if encode_canonical_body(&candidate)
                .map(|body| body.len() <= ARTIFACT_AUTHORITY_PAGE_BODY_BYTES)
                .unwrap_or(false)
            {
                break;
            }
            end -= 1;
        }
        if end == start {
            return Err(ArtifactAuthorityShapeError::InvalidPage);
        }
        ranges.push(start..end);
        start = end;
    }
    Ok(ranges)
}

pub(super) fn carrier_digest(
    carrier: &ArtifactAuthorityCarrier,
) -> Result<[u8; 32], ArtifactAuthorityShapeError> {
    carrier.validate_shape()?;
    carrier_digest_unchecked(carrier)
}

pub(super) fn carrier_digest_unchecked(
    carrier: &ArtifactAuthorityCarrier,
) -> Result<[u8; 32], ArtifactAuthorityShapeError> {
    let bytes = postcard::to_allocvec(carrier)
        .map_err(|_| ArtifactAuthorityShapeError::PagePlanMismatch)?;
    Ok(blake3::derive_key(
        "hub.artifact-authority-page-plan.v1",
        &bytes,
    ))
}
