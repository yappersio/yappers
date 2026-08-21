use hub_core::sender_authority::{
    ArtifactAuthorityCarrier, ArtifactAuthorityPage, ArtifactAuthorityPageCursor,
    ArtifactAuthorityPagePlan, ArtifactAuthorityPageSequence, FinalizedArtifactAuthorityEvidence,
    proofless_artifact_authority_page_wire_allowance,
};

use crate::{FrameIoError, ProtocolResourceError};

pub(crate) struct InboundArtifactAuthority {
    pages: ArtifactAuthorityPageSequence,
}

impl InboundArtifactAuthority {
    pub(crate) fn new(authority: &ArtifactAuthorityCarrier) -> Result<Self, FrameIoError> {
        Ok(Self {
            pages: ArtifactAuthorityPageSequence::new(authority)
                .map_err(|_| invalid_artifact_authority())?,
        })
    }

    pub(crate) fn accept_page(&mut self, page: &ArtifactAuthorityPage) -> Result<(), FrameIoError> {
        self.pages
            .accept_page(page)
            .map_err(|_| invalid_artifact_authority())
    }

    #[must_use]
    pub(crate) fn pages_complete(&self) -> bool {
        self.pages.pages_complete()
    }

    pub(crate) fn accept_eof_and_finalize(
        mut self,
    ) -> Result<FinalizedArtifactAuthorityEvidence, FrameIoError> {
        self.pages
            .accept_eof()
            .map_err(|_| invalid_artifact_authority())?;
        self.pages
            .finalize()
            .map_err(|_| invalid_artifact_authority())
    }
}

pub(crate) struct OutboundArtifactAuthority<'a> {
    pages: ArtifactAuthorityPageCursor<'a>,
    exact_framed_bytes: u64,
}

impl<'a> OutboundArtifactAuthority<'a> {
    pub(crate) fn new(
        authority: &'a ArtifactAuthorityCarrier,
        plan: &'a ArtifactAuthorityPagePlan,
    ) -> Result<Self, FrameIoError> {
        authority
            .validate_shape()
            .map_err(|_| invalid_artifact_authority())?;
        plan.validate_for_carrier(authority)
            .map_err(|_| invalid_artifact_authority())?;
        let exact_framed_bytes = u64::try_from(
            plan.exact_framed_bytes()
                .map_err(|_| invalid_artifact_authority())?,
        )
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        let allowance = proofless_artifact_authority_page_wire_allowance(authority)
            .map_err(|_| invalid_artifact_authority())?;
        if exact_framed_bytes > allowance {
            return Err(invalid_artifact_authority());
        }
        Ok(Self {
            pages: plan.cursor(),
            exact_framed_bytes,
        })
    }

    #[must_use]
    pub(crate) const fn exact_framed_bytes(&self) -> u64 {
        self.exact_framed_bytes
    }

    pub(crate) fn next_page(&mut self) -> Result<Option<ArtifactAuthorityPage>, FrameIoError> {
        self.pages
            .next_page()
            .map_err(|_| invalid_artifact_authority())
    }
}

pub(crate) fn invalid_artifact_authority() -> FrameIoError {
    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
        body_name: "artifact-authority-pages-v1",
        error: hub_core::codec::CanonicalShapeError::new(
            "artifact authority pages do not match carrier",
        ),
    })
}
