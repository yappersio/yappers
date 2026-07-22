use hub_core::{
    codec::encode_canonical_body,
    frame::FRAME_HEADER_LEN,
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapPage,
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapShapeError,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS, assemble_hub_card_governance_bootstrap_pages,
    },
    limits::MANIFEST_REFRESH_BODY_BYTES,
    manifest_refresh::ManifestRefreshBody,
    message::MessageType,
};

use crate::resources::AUTHORITY_PAGE_FRAME_TIMEOUT;
use crate::{
    AuthenticatedTransportPeer, HubConnection, IrohEndpoint, IrohEndpointAddr, ProtocolLimits,
    read_frame, write_wire_body,
};

use super::{FINISH_TIMEOUT, ManifestRefreshClientError};

/// Allows 64 MiB of closure bytes plus 64 MiB of repeated metadata and framing.
pub const MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct HubCardGovernanceBootstrapResponseBuilder {
    candidate_card: HubCard,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
    operation_count: usize,
    aggregate_closure_bytes: usize,
    encoded_session_bytes: usize,
    complete: bool,
}

impl HubCardGovernanceBootstrapResponseBuilder {
    pub fn new(
        candidate_card: HubCard,
        request: &HubCardGovernanceBootstrapRequest,
        anchor: HubCardGovernanceBootstrapAnchor,
    ) -> Result<Self, HubCardGovernanceBootstrapResponseBuildError> {
        request.validate_for_card(&candidate_card)?;
        anchor.validate_for_request(request)?;
        let encoded_session_bytes = reserve_session_bytes(
            encoded_request_frame_bytes(request)?,
            encoded_anchor_frame_bytes(&anchor)?,
        )?;
        Ok(Self {
            candidate_card,
            anchor,
            pages: Vec::new(),
            operation_count: 0,
            aggregate_closure_bytes: 0,
            encoded_session_bytes,
            complete: false,
        })
    }

    pub fn push(
        &mut self,
        page: HubCardGovernanceBootstrapPage,
    ) -> Result<(), HubCardGovernanceBootstrapResponseBuildError> {
        let claimed_operations = self.anchor.unsigned.operation_count as usize;
        let maximum_pages = claimed_operations.div_ceil(usize::from(self.anchor.unsigned.limit));
        if self.complete || self.pages.len() >= maximum_pages {
            return Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination);
        }
        page.validate_for_anchor(&self.anchor)?;
        if page.unsigned.page_index != self.pages.len() as u32 {
            return Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination);
        }
        if let (Some(previous), Some(first)) = (
            self.pages.last().and_then(|page| {
                page.unsigned
                    .envelopes
                    .as_slice()
                    .last()
                    .map(|envelope| envelope.unsigned.governance_op_id)
            }),
            page.unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && previous >= first
        {
            return Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination);
        }

        let operation_count = self
            .operation_count
            .checked_add(page.unsigned.envelopes.len())
            .filter(|count| {
                *count <= claimed_operations
                    && *count <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS
            })
            .ok_or(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
        let aggregate_closure_bytes = reserve_closure_bytes(
            self.aggregate_closure_bytes,
            page.unsigned.envelopes.as_slice(),
            self.anchor.unsigned.aggregate_closure_byte_count as usize,
        )?;
        let encoded_session_bytes =
            reserve_session_bytes(self.encoded_session_bytes, encoded_page_frame_bytes(&page)?)?;
        let exact_claims = operation_count == claimed_operations
            && aggregate_closure_bytes
                == self.anchor.unsigned.aggregate_closure_byte_count as usize;
        if page.unsigned.complete != exact_claims {
            return Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination);
        }

        self.operation_count = operation_count;
        self.aggregate_closure_bytes = aggregate_closure_bytes;
        self.encoded_session_bytes = encoded_session_bytes;
        self.complete = page.unsigned.complete;
        self.pages.push(page);
        Ok(())
    }

    pub fn finish(
        self,
        request: &HubCardGovernanceBootstrapRequest,
    ) -> Result<
        PreparedHubCardGovernanceBootstrapResponse,
        HubCardGovernanceBootstrapResponseBuildError,
    > {
        if !self.complete || self.pages.is_empty() {
            return Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination);
        }
        assemble_hub_card_governance_bootstrap_pages(
            &self.candidate_card,
            request,
            &self.anchor,
            &self.pages,
        )?;
        Ok(PreparedHubCardGovernanceBootstrapResponse {
            request_id: request.request_id,
            anchor: self.anchor,
            pages: self.pages,
        })
    }
}

#[derive(Debug)]
pub struct PreparedHubCardGovernanceBootstrapResponse {
    pub(super) request_id: hub_core::ids::HubCardGovernanceBootstrapRequestId,
    pub(super) anchor: HubCardGovernanceBootstrapAnchor,
    pub(super) pages: Vec<HubCardGovernanceBootstrapPage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubCardGovernanceBootstrapResponse {
    authenticated_peer: AuthenticatedTransportPeer,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
}

impl HubCardGovernanceBootstrapResponse {
    #[must_use]
    pub const fn authenticated_peer(&self) -> AuthenticatedTransportPeer {
        self.authenticated_peer
    }

    #[must_use]
    pub const fn anchor(&self) -> &HubCardGovernanceBootstrapAnchor {
        &self.anchor
    }

    #[must_use]
    pub fn pages(&self) -> &[HubCardGovernanceBootstrapPage] {
        &self.pages
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        AuthenticatedTransportPeer,
        HubCardGovernanceBootstrapAnchor,
        Vec<HubCardGovernanceBootstrapPage>,
    ) {
        (self.authenticated_peer, self.anchor, self.pages)
    }
}

pub(super) async fn fetch(
    connection: &HubConnection,
    authenticated_peer: AuthenticatedTransportPeer,
    candidate_card: &HubCard,
    request: &HubCardGovernanceBootstrapRequest,
    limits: ProtocolLimits,
) -> Result<HubCardGovernanceBootstrapResponse, ManifestRefreshClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = ManifestRefreshBody::from_hub_card_governance_bootstrap_request(request)?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    stream.finish_request()?;

    let anchor_frame = read_frame(
        stream.recv_mut(),
        &[MessageType::ManifestRefresh],
        limits.frame_read_timeout,
    )
    .await?;
    let anchor = anchor_frame
        .decode::<ManifestRefreshBody>()?
        .decode_hub_card_governance_bootstrap_anchor()?;
    let mut response =
        HubCardGovernanceBootstrapResponseBuilder::new(candidate_card.clone(), request, anchor)?;

    loop {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            AUTHORITY_PAGE_FRAME_TIMEOUT,
        )
        .await?;
        if frame.body().len() > MANIFEST_REFRESH_BODY_BYTES {
            return Err(ManifestRefreshClientError::ResponseTooLarge);
        }
        let page = frame
            .decode::<ManifestRefreshBody>()?
            .decode_hub_card_governance_bootstrap_page()?;
        let complete = page.unsigned.complete;
        response.push(page)?;
        if complete {
            break;
        }
    }
    stream.require_response_end(FINISH_TIMEOUT).await?;
    let prepared = response.finish(request)?;
    Ok(HubCardGovernanceBootstrapResponse {
        authenticated_peer,
        anchor: prepared.anchor,
        pages: prepared.pages,
    })
}

pub(super) fn validate_client_endpoints(
    endpoint: &IrohEndpoint,
    destination: &IrohEndpointAddr,
    request: &HubCardGovernanceBootstrapRequest,
) -> bool {
    endpoint.id().as_bytes() == request.unsigned.initiator_endpoint_id.as_bytes()
        && destination.id.as_bytes() == request.unsigned.responder_endpoint_id.as_bytes()
}

fn encoded_anchor_frame_bytes(
    anchor: &HubCardGovernanceBootstrapAnchor,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    let body = ManifestRefreshBody::from_hub_card_governance_bootstrap_anchor(anchor)
        .map_err(|_| HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
    encoded_frame_bytes(&body)
}

fn encoded_request_frame_bytes(
    request: &HubCardGovernanceBootstrapRequest,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    let body = ManifestRefreshBody::from_hub_card_governance_bootstrap_request(request)
        .map_err(|_| HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
    encoded_frame_bytes(&body)
}

fn encoded_page_frame_bytes(
    page: &HubCardGovernanceBootstrapPage,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    let body = ManifestRefreshBody::from_hub_card_governance_bootstrap_page(page)
        .map_err(|_| HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
    encoded_frame_bytes(&body)
}

fn encoded_frame_bytes(
    body: &ManifestRefreshBody,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    let encoded = encode_canonical_body(body)
        .map_err(|_| HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
    if encoded.len() > MANIFEST_REFRESH_BODY_BYTES {
        return Err(HubCardGovernanceBootstrapResponseBuildError::ResponseTooLarge);
    }
    FRAME_HEADER_LEN
        .checked_add(encoded.len())
        .ok_or(HubCardGovernanceBootstrapResponseBuildError::ResponseTooLarge)
}

fn reserve_closure_bytes(
    current: usize,
    envelopes: &[RootGovernanceEnvelope],
    claimed: usize,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    envelopes.iter().try_fold(current, |total, envelope| {
        let encoded = encode_canonical_body(envelope)
            .map_err(|_| HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)?;
        total
            .checked_add(encoded.len())
            .filter(|next| {
                *next <= claimed
                    && *next <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
            })
            .ok_or(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)
    })
}

fn reserve_session_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, HubCardGovernanceBootstrapResponseBuildError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES)
        .ok_or(HubCardGovernanceBootstrapResponseBuildError::ResponseTooLarge)
}

#[derive(Debug, thiserror::Error)]
pub enum HubCardGovernanceBootstrapResponseBuildError {
    #[error(transparent)]
    Shape(#[from] HubCardGovernanceBootstrapShapeError),
    #[error("Hub Card governance bootstrap response pagination is invalid")]
    InvalidPagination,
    #[error("Hub Card governance bootstrap response exceeds bounded byte limits")]
    ResponseTooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_session_budget_rejects_before_growth() {
        assert_eq!(
            reserve_session_bytes(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES - 1, 1).unwrap(),
            MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES
        );
        assert!(matches!(
            reserve_session_bytes(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES, 1),
            Err(HubCardGovernanceBootstrapResponseBuildError::ResponseTooLarge)
        ));
        assert!(matches!(
            reserve_session_bytes(usize::MAX, 1),
            Err(HubCardGovernanceBootstrapResponseBuildError::ResponseTooLarge)
        ));
    }
}
