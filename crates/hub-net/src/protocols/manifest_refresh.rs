use std::{future::Future, time::Duration};

#[path = "manifest_refresh_public.rs"]
mod public;

pub use public::{
    HubCardGovernanceBootstrapResponse, HubCardGovernanceBootstrapResponseBuildError,
    HubCardGovernanceBootstrapResponseBuilder, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES,
    PreparedHubCardGovernanceBootstrapResponse,
};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    governance::GovernanceRefs,
    ids::{
        DeviceId, GovernanceOpId, ManifestId, ManifestRefreshClosureId, ManifestRefreshRequestId,
    },
    limits::MANIFEST_REFRESH_BODY_BYTES,
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_RECORDS, ManifestRefreshBody, ManifestRefreshPage,
        ManifestRefreshRequest, assemble_manifest_refresh_pages,
    },
    message::MessageType,
    wire::ManifestRefreshKind,
};
use iroh::protocol::AcceptError;
use tokio::time::{Instant, timeout, timeout_at};

use crate::resources::{AUTHORITY_PAGE_FRAME_TIMEOUT, AUTHORITY_TRANSFER_HARD_MAX};
use crate::{
    AuthenticatedTransportPeer, AuthorityExchangeDeadline, AuthorityExchangeFrameBudget,
    AuthorityExchangePolicy, FrameIoError, HubBiStream, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, ProtocolResourceError, read_frame_with_authority_exchange_budget,
    write_frame_until, write_wire_body,
};

use super::connection_pool::CONNECTION_IDLE_TIMEOUT;

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
// A terminal route-only page may follow pages containing the maximum record count.
const MAX_MANIFEST_REFRESH_PAGES: usize = MAX_MANIFEST_REFRESH_RECORDS + 1;
const MAX_MANIFEST_REFRESH_REQUEST_BYTES: u64 =
    FRAME_HEADER_LEN as u64 + MANIFEST_REFRESH_BODY_BYTES as u64;

const fn public_bootstrap_exchange_timeout() -> Duration {
    AUTHORITY_TRANSFER_HARD_MAX
}
pub const MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES: usize =
    MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES + MAX_MANIFEST_REFRESH_PAGES * FRAME_HEADER_LEN;
const MAX_MANIFEST_REFRESH_EXCHANGE_BYTES: u64 =
    MAX_MANIFEST_REFRESH_REQUEST_BYTES + MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES as u64;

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
    body_bytes: usize,
    framed_bytes: usize,
}

impl ManifestRefreshResponseBuilder {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pages: Vec::new(),
            body_bytes: 0,
            framed_bytes: 0,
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
        let body_bytes = reserve_response_bytes(self.body_bytes, bytes.len())?;
        let framed_bytes = reserve_framed_response_bytes(self.framed_bytes, bytes.len())?;
        self.pages.push(page);
        self.body_bytes = body_bytes;
        self.framed_bytes = framed_bytes;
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
            body_bytes: self.body_bytes,
            framed_bytes: self.framed_bytes,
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
    body_bytes: usize,
    framed_bytes: usize,
}

#[derive(Debug)]
pub struct ManifestRefreshHandler<S> {
    service: S,
    limits: ProtocolLimits,
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl<S> ManifestRefreshHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::ManifestRefresh),
            deadline_policy: AuthorityExchangePolicy::default(),
            response_frame_limit: MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(mut self, deadline_policy: AuthorityExchangePolicy) -> Self {
        self.deadline_policy = deadline_policy;
        self
    }

    pub fn with_response_frame_limit(
        mut self,
        response_frame_limit: usize,
    ) -> Result<Self, ProtocolResourceError> {
        validate_response_frame_limit(
            response_frame_limit,
            MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
        )?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }
}

impl<S: ManifestRefreshService> HubProtocolHandler for ManifestRefreshHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let stream = timeout_at(first_request_deadline, connection.accept_bi())
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "manifest refresh stream accept deadline elapsed",
                ))
            })?
            .map_err(AcceptError::from_err)?;
        self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
            .await?;
        loop {
            match timeout(CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                Ok(Ok(stream)) => {
                    let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
                        .map_err(AcceptError::from_err)?;
                    let first_request_deadline = deadline
                        .cumulative_deadline(0, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)
                        .map_err(AcceptError::from_err)?;
                    self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
                        .await?;
                }
                // A stream past the limit was refused; the connection stays.
                Ok(Err(HubStreamError::Resource(_))) => continue,
                // The client closed the connection: the normal end.
                Ok(Err(_)) => return Ok(()),
                Err(_) => {
                    connection.close(0u8.into(), b"manifest refresh idle");
                    return Ok(());
                }
            }
        }
    }
}

impl<S: ManifestRefreshService> ManifestRefreshHandler<S> {
    /// Serves one manifest refresh exchange: the request frames and the response.
    async fn serve_stream(
        &self,
        connection: &HubConnection,
        peer: AuthenticatedTransportPeer,
        mut stream: HubBiStream,
        deadline: AuthorityExchangeDeadline,
        first_request_deadline: Instant,
    ) -> Result<(), AcceptError> {
        let local_endpoint_id =
            hub_core::ids::IrohEndpointId::from_bytes(*connection.local_id().as_bytes());
        let request_body_deadline = deadline
            .cumulative_deadline(
                MAX_MANIFEST_REFRESH_REQUEST_BYTES,
                MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
            )
            .map_err(AcceptError::from_err)?;
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            usize::try_from(MAX_MANIFEST_REFRESH_REQUEST_BYTES).map_err(AcceptError::from_err)?,
        );
        let body = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            first_request_deadline,
            request_body_deadline,
            deadline,
            &mut request_budget,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<ManifestRefreshBody>()
        .map_err(AcceptError::from_err)?;
        let request_wire_bytes =
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?;
        let request_deadline = deadline
            .cumulative_deadline(request_wire_bytes, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        timeout_at(request_deadline, stream.require_request_end(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(ManifestRefreshServiceError::Timeout))?
            .map_err(AcceptError::from_err)?;
        match body.kind {
            ManifestRefreshKind::REQUEST => {
                let request = body.decode_request().map_err(AcceptError::from_err)?;
                if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::EndpointMismatch,
                    ));
                }
                let service_deadline = deadline
                    .cumulative_deadline(request_wire_bytes, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)
                    .map_err(AcceptError::from_err)?;
                let response = timeout_at(
                    service_deadline,
                    timeout(
                        self.deadline_policy.service_allowance(),
                        self.service.handle(peer, request.clone()),
                    ),
                )
                .await
                .map_err(|_| AcceptError::from_err(ManifestRefreshServiceError::Timeout))?
                .map_err(|_| AcceptError::from_err(ManifestRefreshServiceError::Timeout))?
                .map_err(AcceptError::from_err)?;
                if response.request_id != request.request_id {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::InvalidPagination,
                    ));
                }
                if response.body_bytes > MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES
                    || response.framed_bytes > self.response_frame_limit
                {
                    return Err(AcceptError::from_err(
                        ManifestRefreshServiceError::ResponseTooLarge,
                    ));
                }
                let response_wire_bytes =
                    u64::try_from(response.framed_bytes).map_err(AcceptError::from_err)?;
                let total_wire_bytes = request_wire_bytes
                    .checked_add(response_wire_bytes)
                    .ok_or_else(|| {
                        AcceptError::from_err(
                            ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                        )
                    })?;
                let response_deadline = deadline
                    .cumulative_deadline(total_wire_bytes, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)
                    .map_err(AcceptError::from_err)?;
                for page in response.pages {
                    let body =
                        ManifestRefreshBody::from_page(&page).map_err(AcceptError::from_err)?;
                    write_wire_value_until(&mut stream, &body, deadline, response_deadline)
                        .await
                        .map_err(AcceptError::from_err)?;
                }
                return timeout_at(response_deadline, stream.finish_response(FINISH_TIMEOUT))
                    .await
                    .map_err(|_| AcceptError::from_err(ManifestRefreshServiceError::Timeout))?
                    .map_err(AcceptError::from_err);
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
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl ManifestRefreshClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::ManifestRefresh),
            deadline_policy: AuthorityExchangePolicy::default(),
            response_frame_limit: MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::ManifestRefresh),
            deadline_policy,
            response_frame_limit: MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
        }
    }

    pub fn with_response_frame_limit(
        mut self,
        response_frame_limit: usize,
    ) -> Result<Self, ProtocolResourceError> {
        validate_response_frame_limit(
            response_frame_limit,
            MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
        )?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }

    #[must_use]
    pub fn with_connection_events(connection_events: crate::HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::ManifestRefresh)
                .with_connection_events(connection_events),
            deadline_policy: AuthorityExchangePolicy::default(),
            response_frame_limit: MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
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
        let request_body = ManifestRefreshBody::from_request(request)?;
        let request_body_bytes =
            encode_canonical_body(&request_body).map_err(FrameIoError::Canonical)?;
        let request_wire_bytes = framed_len(request_body_bytes.len())?;
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)?;
        let connect_deadline =
            deadline.cumulative_deadline(0, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)?;
        let connection = timeout_at(connect_deadline, self.dialer.connect(endpoint, destination))
            .await
            .map_err(|_| ManifestRefreshClientError::Timeout)??;
        let authenticated_peer = AuthenticatedTransportPeer::from_connection(&connection);
        if authenticated_peer.endpoint_id() != expected_remote {
            connection.close(0u8.into(), b"manifest refresh endpoint mismatch");
            return Err(ManifestRefreshClientError::EndpointMismatch);
        }
        let result = exchange_refresh(
            &connection,
            request,
            &request_body_bytes,
            request_wire_bytes,
            deadline,
            self.response_frame_limit,
        )
        .await;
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
    request_body: &[u8],
    request_wire_bytes: u64,
    deadline: AuthorityExchangeDeadline,
    response_frame_limit: usize,
) -> Result<Vec<ManifestRefreshPage>, ManifestRefreshClientError> {
    let request_deadline =
        deadline.cumulative_deadline(request_wire_bytes, MAX_MANIFEST_REFRESH_EXCHANGE_BYTES)?;
    let mut stream = timeout_at(request_deadline, connection.open_bi())
        .await
        .map_err(|_| ManifestRefreshClientError::Timeout)??;
    let request_frame_deadline = deadline.frame_deadline(
        Instant::now(),
        request_wire_bytes,
        MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
        request_deadline,
    )?;
    write_frame_until(
        stream.send_mut(),
        MessageType::ManifestRefresh,
        request_body,
        request_frame_deadline,
    )
    .await?;
    stream.finish_request()?;
    let response_deadline = deadline.cumulative_deadline(
        request_wire_bytes
            .checked_add(
                u64::try_from(response_frame_limit)
                    .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
            )
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
        MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
    )?;
    let mut response_budget = AuthorityExchangeFrameBudget::new(response_frame_limit);
    let mut pages = Vec::new();
    let mut pagination = ManifestRefreshPagination::default();
    loop {
        let header_deadline = if pages.is_empty() {
            request_deadline
        } else {
            deadline.frame_deadline(
                Instant::now(),
                FRAME_HEADER_LEN as u64,
                u64::try_from(response_frame_limit)
                    .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
                response_deadline,
            )?
        };
        let frame = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            header_deadline,
            response_deadline,
            deadline,
            &mut response_budget,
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
    timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| ManifestRefreshClientError::Timeout)??;
    assemble_manifest_refresh_pages(request, &pages)?;
    Ok(pages)
}

fn framed_len(body_len: usize) -> Result<u64, ProtocolResourceError> {
    u64::try_from(
        FRAME_HEADER_LEN
            .checked_add(body_len)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
    )
    .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
}

async fn write_wire_value_until<T: WireBody>(
    stream: &mut crate::HubBiStream,
    value: &T,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    let frame_bytes = framed_len(body.len())?;
    let frame_deadline = deadline.frame_deadline(
        Instant::now(),
        frame_bytes,
        MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
        phase_deadline,
    )?;
    write_frame_until(stream.send_mut(), T::MESSAGE_TYPE, &body, frame_deadline).await
}

fn reserve_response_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, ManifestRefreshServiceError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES)
        .ok_or(ManifestRefreshServiceError::ResponseTooLarge)
}

fn reserve_framed_response_bytes(
    current: usize,
    body_bytes: usize,
) -> Result<usize, ManifestRefreshServiceError> {
    let frame_bytes = FRAME_HEADER_LEN
        .checked_add(body_bytes)
        .ok_or(ManifestRefreshServiceError::ResponseTooLarge)?;
    current
        .checked_add(frame_bytes)
        .filter(|total| *total <= MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES)
        .ok_or(ManifestRefreshServiceError::ResponseTooLarge)
}

fn validate_response_frame_limit(
    limit: usize,
    production_limit: usize,
) -> Result<(), ProtocolResourceError> {
    if limit == 0 || limit > production_limit {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
    }
    Ok(())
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
    #[error("manifest-refresh exchange deadline elapsed")]
    Timeout,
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
    Resource(#[from] ProtocolResourceError),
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
            reserve_response_bytes(MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES - 1, 1).unwrap(),
            MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES
        );
        assert!(matches!(
            reserve_response_bytes(MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES, 1),
            Err(ManifestRefreshServiceError::ResponseTooLarge)
        ));
        assert!(matches!(
            reserve_response_bytes(usize::MAX, 1),
            Err(ManifestRefreshServiceError::ResponseTooLarge)
        ));
        assert_eq!(
            reserve_framed_response_bytes(
                MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES - FRAME_HEADER_LEN,
                0,
            )
            .unwrap(),
            MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES
        );
        assert!(matches!(
            reserve_framed_response_bytes(
                MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES - FRAME_HEADER_LEN,
                1,
            ),
            Err(ManifestRefreshServiceError::ResponseTooLarge)
        ));
        let framed_response_bytes = MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES;
        assert!(framed_response_bytes > MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES);
    }

    #[test]
    fn manifest_refresh_production_deadline_covers_exact_admitted_exchange() {
        let policy = AuthorityExchangePolicy::default();
        assert!(
            policy
                .admitted_exchange_duration(
                    MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
                    MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
                )
                .unwrap()
                <= AUTHORITY_TRANSFER_HARD_MAX
        );
        assert_eq!(
            policy
                .admitted_exchange_duration(
                    MAX_MANIFEST_REFRESH_EXCHANGE_BYTES + 1,
                    MAX_MANIFEST_REFRESH_EXCHANGE_BYTES,
                )
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(
            policy
                .admitted_exchange_duration(u64::MAX, u64::MAX)
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeArithmeticOverflow
        );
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
