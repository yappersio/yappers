use std::{future::Future, time::Duration};

#[path = "manifest_refresh_public.rs"]
mod public;

pub use public::{
    HubCardGovernanceBootstrapResponse, HubCardGovernanceBootstrapResponseBuildError,
    HubCardGovernanceBootstrapResponseBuilder, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES,
    PreparedHubCardGovernanceBootstrapResponse,
};

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{
        DeviceId, GovernanceOpId, ManifestId, ManifestRefreshClosureId, ManifestRefreshRequestId,
    },
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_RECORDS, ManifestRefreshBody, ManifestRefreshPage,
        ManifestRefreshRequest, assemble_manifest_refresh_pages,
    },
    message::MessageType,
    wire::ManifestRefreshKind,
};
use iroh::protocol::AcceptError;

use crate::resources::{AUTHORITY_PAGE_FRAME_TIMEOUT, AUTHORITY_TRANSFER_HARD_MAX};
use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
// A terminal route-only page may follow pages containing the maximum record count.
const MAX_MANIFEST_REFRESH_PAGES: usize = MAX_MANIFEST_REFRESH_RECORDS + 1;

const fn public_bootstrap_exchange_timeout() -> Duration {
    AUTHORITY_TRANSFER_HARD_MAX
}
const MAX_MANIFEST_REFRESH_SESSION_BYTES: usize = 64 * 1024 * 1024;

pub trait ManifestRefreshService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: ManifestRefreshRequest,
    ) -> impl Future<Output = Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError>> + Send;

    fn handle_public_hub_card_governance_bootstrap(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapRequest,
    ) -> impl Future<
        Output = Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshServiceError>,
    > + Send {
        async { Err(ManifestRefreshServiceError::Rejected) }
    }
}

#[derive(Debug)]
pub struct ManifestRefreshResponseBuilder {
    pages: Vec<ManifestRefreshPage>,
    encoded_bytes: usize,
}

impl ManifestRefreshResponseBuilder {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pages: Vec::new(),
            encoded_bytes: 0,
        }
    }

    pub fn push(&mut self, page: ManifestRefreshPage) -> Result<(), ManifestRefreshServiceError> {
        if self.pages.len() == MAX_MANIFEST_REFRESH_PAGES {
            return Err(ManifestRefreshServiceError::InvalidPagination);
        }
        let body = ManifestRefreshBody::from_page(&page)
            .map_err(|_| ManifestRefreshServiceError::InvalidPagination)?;
        let bytes = encode_canonical_body(&body)
            .map_err(|_| ManifestRefreshServiceError::InvalidPagination)?;
        let encoded_bytes = reserve_response_bytes(self.encoded_bytes, bytes.len())?;
        self.pages.push(page);
        self.encoded_bytes = encoded_bytes;
        Ok(())
    }

    pub fn finish(
        self,
        request: &ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        assemble_manifest_refresh_pages(request, &self.pages)
            .map_err(|_| ManifestRefreshServiceError::InvalidPagination)?;
        Ok(PreparedManifestRefreshResponse {
            request_id: request.request_id,
            pages: self.pages,
        })
    }
}

impl Default for ManifestRefreshResponseBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub struct PreparedManifestRefreshResponse {
    request_id: ManifestRefreshRequestId,
    pages: Vec<ManifestRefreshPage>,
}

#[derive(Debug)]
pub struct ManifestRefreshHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> ManifestRefreshHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::ManifestRefresh),
        }
    }
}

impl<S: ManifestRefreshService> HubProtocolHandler for ManifestRefreshHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let local_endpoint_id =
            hub_core::ids::IrohEndpointId::from_bytes(*connection.local_id().as_bytes());
        let mut stream =
            tokio::time::timeout(self.limits.connection_timeout, connection.accept_bi())
                .await
                .map_err(|_| {
                    AcceptError::from_err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "manifest refresh stream accept deadline elapsed",
                    ))
                })?
                .map_err(AcceptError::from_err)?;
        let body = read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<ManifestRefreshBody>()
        .map_err(AcceptError::from_err)?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        match body.kind {
            ManifestRefreshKind::REQUEST => {
                let request = body.decode_request().map_err(AcceptError::from_err)?;
                if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::EndpointMismatch,
                    ));
                }
                let response = self
                    .service
                    .handle(peer, request.clone())
                    .await
                    .map_err(AcceptError::from_err)?;
                if response.request_id != request.request_id {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::InvalidPagination,
                    ));
                }
                for page in response.pages {
                    let body =
                        ManifestRefreshBody::from_page(&page).map_err(AcceptError::from_err)?;
                    write_wire_body(stream.send_mut(), &body, self.limits.frame_write_timeout)
                        .await
                        .map_err(AcceptError::from_err)?;
                }
            }
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST => {
                let request = body
                    .decode_hub_card_governance_bootstrap_request()
                    .map_err(AcceptError::from_err)?;
                if request.unsigned.initiator_endpoint_id != peer.endpoint_id()
                    || request.unsigned.responder_endpoint_id != local_endpoint_id
                {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::EndpointMismatch,
                    ));
                }
                let response = self
                    .service
                    .handle_public_hub_card_governance_bootstrap(peer, request.clone())
                    .await
                    .map_err(AcceptError::from_err)?;
                if response.request_id != request.request_id {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::InvalidPagination,
                    ));
                }
                let anchor_body = ManifestRefreshBody::from_hub_card_governance_bootstrap_anchor(
                    &response.anchor,
                )
                .map_err(AcceptError::from_err)?;
                write_wire_body(
                    stream.send_mut(),
                    &anchor_body,
                    self.limits.frame_write_timeout,
                )
                .await
                .map_err(AcceptError::from_err)?;
                for page in response.pages {
                    let body = ManifestRefreshBody::from_hub_card_governance_bootstrap_page(&page)
                        .map_err(AcceptError::from_err)?;
                    write_wire_body(stream.send_mut(), &body, AUTHORITY_PAGE_FRAME_TIMEOUT)
                        .await
                        .map_err(AcceptError::from_err)?;
                }
            }
            _ => {
                return Err(AcceptError::from_err(
                    ManifestRefreshServiceError::InvalidPagination,
                ));
            }
        }
        stream
            .finish_response(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRefreshResponse {
    authenticated_peer: AuthenticatedTransportPeer,
    pages: Vec<ManifestRefreshPage>,
}

impl ManifestRefreshResponse {
    #[must_use]
    pub const fn authenticated_peer(&self) -> AuthenticatedTransportPeer {
        self.authenticated_peer
    }

    #[must_use]
    pub fn pages(&self) -> &[ManifestRefreshPage] {
        &self.pages
    }

    #[must_use]
    pub fn into_parts(self) -> (AuthenticatedTransportPeer, Vec<ManifestRefreshPage>) {
        (self.authenticated_peer, self.pages)
    }
}

#[derive(Clone, Debug)]
pub struct ManifestRefreshClient {
    dialer: HubDialer,
}

impl ManifestRefreshClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::ManifestRefresh),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: crate::HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::ManifestRefresh)
                .with_connection_events(connection_events),
        }
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &ManifestRefreshRequest,
    ) -> Result<ManifestRefreshResponse, ManifestRefreshClientError> {
        let expected_local = request.unsigned.initiator_endpoint_id;
        let expected_remote = request.unsigned.responder_endpoint_id;
        if endpoint.id().as_bytes() != expected_local.as_bytes()
            || destination.id.as_bytes() != expected_remote.as_bytes()
        {
            return Err(ManifestRefreshClientError::EndpointMismatch);
        }
        let connection = self.dialer.connect(endpoint, destination).await?;
        let authenticated_peer = AuthenticatedTransportPeer::from_connection(&connection);
        if authenticated_peer.endpoint_id() != expected_remote {
            connection.close(0u8.into(), b"manifest refresh endpoint mismatch");
            return Err(ManifestRefreshClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_refresh(&connection, request, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(ManifestRefreshClientError::Timeout),
        };
        connection.close(0u8.into(), b"manifest refresh complete");
        result.map(|pages| ManifestRefreshResponse {
            authenticated_peer,
            pages,
        })
    }

    pub async fn fetch_hub_card_governance_bootstrap(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        candidate_card: &hub_core::hub_card::HubCard,
        request: &hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapRequest,
    ) -> Result<HubCardGovernanceBootstrapResponse, ManifestRefreshClientError> {
        if !public::validate_client_endpoints(endpoint, &destination, request) {
            return Err(ManifestRefreshClientError::EndpointMismatch);
        }
        request
            .validate_for_card(candidate_card)
            .map_err(HubCardGovernanceBootstrapResponseBuildError::from)?;
        let connection = self.dialer.connect(endpoint, destination).await?;
        let authenticated_peer = AuthenticatedTransportPeer::from_connection(&connection);
        if authenticated_peer.endpoint_id() != request.unsigned.responder_endpoint_id {
            connection.close(0u8.into(), b"manifest refresh endpoint mismatch");
            return Err(ManifestRefreshClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            public_bootstrap_exchange_timeout(),
            public::fetch(
                &connection,
                authenticated_peer,
                candidate_card,
                request,
                self.dialer.limits(),
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(ManifestRefreshClientError::Timeout),
        };
        connection.close(0u8.into(), b"manifest refresh complete");
        result
    }
}

impl Default for ManifestRefreshClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_refresh(
    connection: &HubConnection,
    request: &ManifestRefreshRequest,
    limits: ProtocolLimits,
) -> Result<Vec<ManifestRefreshPage>, ManifestRefreshClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = ManifestRefreshBody::from_request(request)?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    stream.finish_request()?;
    let mut pages = Vec::new();
    let mut pagination = ManifestRefreshPagination::default();
    loop {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            limits.frame_read_timeout,
        )
        .await?;
        let encoded_len = frame.body().len();
        let page = frame.decode::<ManifestRefreshBody>()?.decode_page()?;
        let complete = page.unsigned.complete;
        pagination.push(request, &page, encoded_len)?;
        pages.push(page);
        if complete {
            break;
        }
    }
    stream.require_response_end(FINISH_TIMEOUT).await?;
    assemble_manifest_refresh_pages(request, &pages)?;
    Ok(pages)
}

fn reserve_response_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, ManifestRefreshServiceError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_MANIFEST_REFRESH_SESSION_BYTES)
        .ok_or(ManifestRefreshServiceError::ResponseTooLarge)
}

#[derive(Default)]
struct ManifestRefreshPagination {
    closure_id: Option<ManifestRefreshClosureId>,
    target_manifest_id: Option<ManifestId>,
    target_governance_heads: Option<GovernanceRefs>,
    responder_selector: Option<(DeviceId, u32)>,
    prior_cursor: Option<GovernanceOpId>,
    record_count: usize,
    page_count: usize,
    encoded_bytes: usize,
}

impl ManifestRefreshPagination {
    fn push(
        &mut self,
        request: &ManifestRefreshRequest,
        page: &ManifestRefreshPage,
        encoded_len: usize,
    ) -> Result<(), ManifestRefreshClientError> {
        if self.page_count == MAX_MANIFEST_REFRESH_PAGES {
            return Err(ManifestRefreshClientError::InvalidPagination);
        }
        page.validate_shape()?;
        let unsigned = &page.unsigned;
        let selector = (
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
        );
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.requester_account != request.unsigned.requester_account
            || unsigned.responder_account != request.unsigned.responder_account
            || unsigned.responder_device_id != request.unsigned.responder_device_id
            || unsigned.responder_device_generation != request.unsigned.responder_device_generation
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != self.page_count as u32
            || unsigned.envelopes.len() > usize::from(request.unsigned.limit)
            || self
                .closure_id
                .is_some_and(|expected| expected != unsigned.closure_id)
            || self
                .target_manifest_id
                .is_some_and(|expected| expected != unsigned.target_manifest_id)
            || self
                .target_governance_heads
                .as_ref()
                .is_some_and(|expected| expected != &unsigned.target_governance_heads)
            || self
                .responder_selector
                .is_some_and(|expected| expected != selector)
        {
            return Err(ManifestRefreshClientError::InvalidPagination);
        }
        if let (Some(cursor), Some(first)) = (
            self.prior_cursor,
            unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && first <= cursor
        {
            return Err(ManifestRefreshClientError::InvalidPagination);
        }
        let record_count = self
            .record_count
            .checked_add(unsigned.envelopes.len())
            .filter(|count| *count <= MAX_MANIFEST_REFRESH_RECORDS)
            .ok_or(ManifestRefreshClientError::InvalidPagination)?;
        let encoded_bytes = reserve_response_bytes(self.encoded_bytes, encoded_len)
            .map_err(|_| ManifestRefreshClientError::ResponseTooLarge)?;
        self.closure_id = Some(unsigned.closure_id);
        self.target_manifest_id = Some(unsigned.target_manifest_id);
        self.target_governance_heads = Some(unsigned.target_governance_heads.clone());
        self.responder_selector = Some(selector);
        self.prior_cursor = unsigned.next_cursor;
        self.record_count = record_count;
        self.encoded_bytes = encoded_bytes;
        self.page_count += 1;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestRefreshServiceError {
    #[error("manifest-refresh application rejected or cannot serve the request")]
    Rejected,
    #[error("manifest-refresh request EndpointId does not match the authenticated peer")]
    EndpointMismatch,
    #[error("manifest-refresh service produced invalid pagination")]
    InvalidPagination,
    #[error("manifest-refresh response exceeds the session byte budget")]
    ResponseTooLarge,
    #[error(transparent)]
    InvalidPublicResponse(#[from] HubCardGovernanceBootstrapResponseBuildError),
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestRefreshClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] hub_core::manifest_refresh::ManifestRefreshError),
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error("manifest-refresh EndpointIds do not match the local endpoint and destination")]
    EndpointMismatch,
    #[error("manifest-refresh response exceeds the session byte budget")]
    ResponseTooLarge,
    #[error("manifest-refresh exchange deadline elapsed")]
    Timeout,
    #[error("manifest-refresh response pagination is invalid")]
    InvalidPagination,
    #[error(transparent)]
    InvalidPublicResponse(#[from] HubCardGovernanceBootstrapResponseBuildError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_budget_rejects_before_growth() {
        assert_eq!(
            reserve_response_bytes(MAX_MANIFEST_REFRESH_SESSION_BYTES - 1, 1).unwrap(),
            MAX_MANIFEST_REFRESH_SESSION_BYTES
        );
        assert!(matches!(
            reserve_response_bytes(MAX_MANIFEST_REFRESH_SESSION_BYTES, 1),
            Err(ManifestRefreshServiceError::ResponseTooLarge)
        ));
        assert!(matches!(
            reserve_response_bytes(usize::MAX, 1),
            Err(ManifestRefreshServiceError::ResponseTooLarge)
        ));
    }

    #[test]
    fn public_bootstrap_uses_hard_cap_without_extending_normal_refresh() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::ManifestRefresh);

        assert_eq!(limits.connection_timeout, Duration::from_secs(60));
        assert_eq!(
            public_bootstrap_exchange_timeout(),
            AUTHORITY_TRANSFER_HARD_MAX
        );
    }
}
