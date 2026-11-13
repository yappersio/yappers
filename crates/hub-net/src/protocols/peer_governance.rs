use std::future::Future;

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    ids::{DeviceId, GovernanceOpId, ManifestId, PeerGovernanceClosureId},
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    peer_governance_exchange::{
        MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES, PeerGovernanceBody, PeerGovernancePage,
        PeerGovernanceRequest,
    },
};
use iroh::protocol::AcceptError;
use tokio::time::{Instant, timeout, timeout_at};

use crate::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AuthenticatedTransportPeer, AuthorityExchangeDeadline,
    AuthorityExchangeFrameBudget, AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError,
    HubBiStream, HubConnectError, HubConnection, HubDialer, HubProtocol, HubProtocolHandler,
    HubStreamError, IrohEndpoint, IrohEndpointAddr, PEER_GOVERNANCE_EXCHANGE_HARD_MAX,
    ProtocolResourceError, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_frame_until,
};

use super::connection_pool::CONNECTION_IDLE_TIMEOUT;

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
const MAX_PEER_GOVERNANCE_PAGES: usize = MAX_PEER_GOVERNANCE_RECORDS;
pub const MAX_PEER_GOVERNANCE_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_PEER_GOVERNANCE_REQUEST_BYTES: u64 = FRAME_HEADER_LEN as u64
    + MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES as u64
    + AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
const MAX_PEER_GOVERNANCE_EXCHANGE_BYTES: u64 =
    MAX_PEER_GOVERNANCE_REQUEST_BYTES + MAX_PEER_GOVERNANCE_RESPONSE_BYTES as u64;

pub trait PeerGovernanceService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError>> + Send;
}

#[derive(Debug)]
pub struct PeerGovernanceHandler<S> {
    service: S,
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl<S> PeerGovernanceHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            deadline_policy: production_deadline_policy(),
            response_frame_limit: MAX_PEER_GOVERNANCE_RESPONSE_BYTES,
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
        validate_response_frame_limit(response_frame_limit)?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }
}

impl<S: PeerGovernanceService> HubProtocolHandler for PeerGovernanceHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let stream = timeout_at(first_request_deadline, connection.accept_bi())
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "peer governance stream accept deadline elapsed",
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
                        .cumulative_deadline(0, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)
                        .map_err(AcceptError::from_err)?;
                    self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
                        .await?;
                }
                // A stream past the limit was refused; the connection stays.
                Ok(Err(HubStreamError::Resource(_))) => continue,
                // The client closed the connection: the normal end.
                Ok(Err(_)) => return Ok(()),
                Err(_) => {
                    connection.close(0u8.into(), b"peer governance idle");
                    return Ok(());
                }
            }
        }
    }
}

impl<S: PeerGovernanceService> PeerGovernanceHandler<S> {
    /// Serves one peer-governance exchange: the request frames, the authority pages, and the
    /// response.
    async fn serve_stream(
        &self,
        connection: &HubConnection,
        peer: AuthenticatedTransportPeer,
        mut stream: HubBiStream,
        deadline: AuthorityExchangeDeadline,
        first_request_deadline: Instant,
    ) -> Result<(), AcceptError> {
        let request_body_deadline = deadline
            .cumulative_deadline(
                FRAME_HEADER_LEN as u64 + MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES as u64,
                MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
            )
            .map_err(AcceptError::from_err)?;
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            usize::try_from(MAX_PEER_GOVERNANCE_REQUEST_BYTES).map_err(AcceptError::from_err)?,
        );
        let request_body = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            first_request_deadline,
            request_body_deadline,
            deadline,
            &mut request_budget,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<PeerGovernanceBody>()
        .map_err(AcceptError::from_err)?;
        let manifest_authority = request_body
            .manifest_authority
            .clone()
            .ok_or_else(|| AcceptError::from_err(PeerGovernanceServiceError::Rejected))?;
        let request = request_body
            .decode_request()
            .map_err(AcceptError::from_err)?;
        if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
            return Err(AcceptError::from_err(
                PeerGovernanceServiceError::EndpointMismatch,
            ));
        }
        let mut authority_admission = connection.begin_authority_transfer();
        let request_deadline = deadline
            .cumulative_deadline(
                MAX_PEER_GOVERNANCE_REQUEST_BYTES,
                MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
            )
            .map_err(AcceptError::from_err)?;
        let authority_pages = timeout_at(
            request_deadline,
            read_inbound_authority_pages(
                &mut stream,
                &manifest_authority,
                deadline,
                request_deadline,
                &mut request_budget,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        let request_wire_bytes =
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?;
        let service_deadline = deadline
            .cumulative_deadline(request_wire_bytes, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        timeout_at(service_deadline, stream.require_request_end(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Timeout))?
            .map_err(AcceptError::from_err)?;
        let pages = timeout_at(
            service_deadline,
            timeout(
                self.deadline_policy.service_allowance(),
                self.service
                    .handle(peer, request.clone(), manifest_authority, authority_pages),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Timeout))?
        .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        let response = prepare_response(&request, &pages, self.response_frame_limit)
            .map_err(AcceptError::from_err)?;
        let response_wire_bytes =
            u64::try_from(response.wire_bytes).map_err(AcceptError::from_err)?;
        let total_wire_bytes = request_wire_bytes
            .checked_add(response_wire_bytes)
            .ok_or_else(|| {
                AcceptError::from_err(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
            })?;
        let response_deadline = deadline
            .cumulative_deadline(total_wire_bytes, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        for body in response.bodies {
            write_body_until(&mut stream, &body, deadline, response_deadline)
                .await
                .map_err(AcceptError::from_err)?;
        }
        timeout_at(response_deadline, stream.finish_response(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Timeout))?
            .map_err(AcceptError::from_err)
    }
}

#[derive(Clone, Debug)]
pub struct PeerGovernanceClient {
    dialer: HubDialer,
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl PeerGovernanceClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::PeerGovernance),
            deadline_policy: production_deadline_policy(),
            response_frame_limit: MAX_PEER_GOVERNANCE_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::PeerGovernance),
            deadline_policy,
            response_frame_limit: MAX_PEER_GOVERNANCE_RESPONSE_BYTES,
        }
    }

    pub fn with_response_frame_limit(
        mut self,
        response_frame_limit: usize,
    ) -> Result<Self, ProtocolResourceError> {
        validate_response_frame_limit(response_frame_limit)?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &PeerGovernanceRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
        let prepared_request = prepare_request(request, manifest_authority, authority_pages)?;
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)?;
        let connect_deadline =
            deadline.cumulative_deadline(0, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)?;
        let connection = timeout_at(connect_deadline, self.dialer.connect(endpoint, destination))
            .await
            .map_err(|_| PeerGovernanceClientError::Timeout)??;
        let result = exchange_governance(
            &connection,
            request,
            prepared_request,
            deadline,
            self.response_frame_limit,
        )
        .await;
        connection.close(0u8.into(), b"peer governance complete");
        result
    }
}

impl Default for PeerGovernanceClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_governance(
    connection: &HubConnection,
    request: &PeerGovernanceRequest,
    prepared_request: PreparedFrames,
    deadline: AuthorityExchangeDeadline,
    response_frame_limit: usize,
) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
    let request_wire_bytes = u64::try_from(prepared_request.wire_bytes)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let request_deadline =
        deadline.cumulative_deadline(request_wire_bytes, MAX_PEER_GOVERNANCE_EXCHANGE_BYTES)?;
    let mut stream = timeout_at(request_deadline, connection.open_bi())
        .await
        .map_err(|_| PeerGovernanceClientError::Timeout)??;
    for body in prepared_request.bodies {
        write_body_until(&mut stream, &body, deadline, request_deadline).await?;
    }
    stream.finish_request()?;
    let response_deadline = deadline.cumulative_deadline(
        request_wire_bytes
            .checked_add(response_frame_limit as u64)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
        MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
    )?;
    let mut response_budget = AuthorityExchangeFrameBudget::new(response_frame_limit);
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_PEER_GOVERNANCE_PAGES {
            return Err(PeerGovernanceClientError::InvalidPagination);
        }
        let header_deadline = if pages.is_empty() {
            request_deadline
        } else {
            deadline.frame_deadline(
                Instant::now(),
                FRAME_HEADER_LEN as u64,
                response_frame_limit as u64,
                response_deadline,
            )?
        };
        let page = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            header_deadline,
            response_deadline,
            deadline,
            &mut response_budget,
        )
        .await?
        .decode::<PeerGovernanceBody>()?
        .decode_page()?;
        let complete = page.unsigned.complete;
        pages.push(page);
        validate_page_sequence(request, &pages)
            .map_err(|_| PeerGovernanceClientError::InvalidPagination)?;
        if complete {
            break;
        }
    }
    timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| PeerGovernanceClientError::Timeout)??;
    Ok(pages)
}

async fn read_inbound_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: &mut AuthorityTransferPermit,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = super::friend_request::ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_PEER_GOVERNANCE_REQUEST_BYTES,
            phase_deadline,
        )?;
        let body = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            admission,
        )
        .await?
        .decode::<PeerGovernanceBody>()?;
        let page = body.decode_manifest_authority_page().map_err(|_| {
            FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                body_name: "peer-governance-manifest-authority-page-v1",
                error: hub_core::codec::CanonicalShapeError::new("invalid manifest authority page"),
            })
        })?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| {
                    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                        body_name: "peer-governance-manifest-authority-page-v1",
                        error: hub_core::codec::CanonicalShapeError::new(
                            "invalid manifest authority page",
                        ),
                    })
                })?;
            return Ok(pages);
        }
    }
}

#[derive(Debug)]
struct PreparedFrames {
    bodies: Vec<Vec<u8>>,
    wire_bytes: usize,
}

fn prepare_request(
    request: &PeerGovernanceRequest,
    authority: &ManifestAuthorityCarrier,
    authority_pages: &[ManifestAuthorityPage],
) -> Result<PreparedFrames, PeerGovernanceClientError> {
    if authority.requires_pages() == authority_pages.is_empty() {
        return Err(PeerGovernanceClientError::InvalidAuthority);
    }
    let mut bodies = Vec::with_capacity(1 + authority_pages.len());
    bodies.push(encode_body(&PeerGovernanceBody::from_request(
        request,
        authority.clone(),
    )?)?);
    for page in authority_pages {
        bodies.push(encode_body(
            &PeerGovernanceBody::from_manifest_authority_page(page)?,
        )?);
    }
    let request_limit = usize::try_from(MAX_PEER_GOVERNANCE_REQUEST_BYTES)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let wire_bytes = admitted_wire_bytes(&bodies, request_limit)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

fn prepare_response(
    request: &PeerGovernanceRequest,
    pages: &[PeerGovernancePage],
    response_frame_limit: usize,
) -> Result<PreparedFrames, PeerGovernanceServiceError> {
    validate_pages(request, pages)?;
    let bodies = pages
        .iter()
        .map(|page| {
            PeerGovernanceBody::from_page(page)
                .map_err(|_| PeerGovernanceServiceError::InvalidPagination)
                .and_then(|body| {
                    encode_canonical_body(&body)
                        .map_err(|_| PeerGovernanceServiceError::InvalidPagination)
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let wire_bytes = admitted_wire_bytes(&bodies, response_frame_limit)
        .map_err(|_| PeerGovernanceServiceError::ResponseTooLarge)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

fn production_deadline_policy() -> AuthorityExchangePolicy {
    AuthorityExchangePolicy::production(PEER_GOVERNANCE_EXCHANGE_HARD_MAX)
        .expect("peer governance production deadline policy must be valid")
}

fn validate_response_frame_limit(limit: usize) -> Result<(), ProtocolResourceError> {
    if limit == 0 || limit > MAX_PEER_GOVERNANCE_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
    }
    Ok(())
}

fn encode_body<T: WireBody>(value: &T) -> Result<Vec<u8>, FrameIoError> {
    encode_canonical_body(value).map_err(FrameIoError::Canonical)
}

fn admitted_wire_bytes(bodies: &[Vec<u8>], limit: usize) -> Result<usize, ProtocolResourceError> {
    bodies.iter().try_fold(0_usize, |current, body| {
        reserve_wire_bytes(current, body.len(), limit)
    })
}

fn reserve_wire_bytes(
    current: usize,
    body_len: usize,
    limit: usize,
) -> Result<usize, ProtocolResourceError> {
    let frame_bytes = FRAME_HEADER_LEN
        .checked_add(body_len)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let total = current
        .checked_add(frame_bytes)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    if total > limit {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
    }
    Ok(total)
}

async fn write_body_until(
    stream: &mut crate::HubBiStream,
    body: &[u8],
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    let frame_bytes = u64::try_from(
        FRAME_HEADER_LEN
            .checked_add(body.len())
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
    )
    .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let frame_deadline = deadline.frame_deadline(
        Instant::now(),
        frame_bytes,
        MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
        phase_deadline,
    )?;
    write_frame_until(
        stream.send_mut(),
        MessageType::PeerGovernance,
        body,
        frame_deadline,
    )
    .await
}

fn validate_pages(
    request: &PeerGovernanceRequest,
    pages: &[PeerGovernancePage],
) -> Result<(), PeerGovernanceServiceError> {
    if pages.is_empty() || pages.len() > MAX_PEER_GOVERNANCE_PAGES {
        return Err(PeerGovernanceServiceError::InvalidPagination);
    }
    validate_page_sequence(request, pages)
        .map_err(|_| PeerGovernanceServiceError::InvalidPagination)?;
    if !pages.last().is_some_and(|page| page.unsigned.complete) {
        return Err(PeerGovernanceServiceError::InvalidPagination);
    }
    Ok(())
}

fn validate_page_sequence(
    request: &PeerGovernanceRequest,
    pages: &[PeerGovernancePage],
) -> Result<(), ()> {
    let mut closure_id: Option<PeerGovernanceClosureId> = None;
    let mut responder_selector: Option<(DeviceId, u32, ManifestId)> = None;
    let mut prior_cursor: Option<GovernanceOpId> = None;
    let mut record_count = 0_usize;
    for (index, page) in pages.iter().enumerate() {
        let unsigned = &page.unsigned;
        let selector = (
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
            unsigned.responder_manifest_id,
        );
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.local_account != request.unsigned.local_account
            || unsigned.peer_account != request.unsigned.peer_account
            || unsigned.target_manifest_id != request.unsigned.target_manifest_id
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != index as u32
            || closure_id.is_some_and(|expected| expected != unsigned.closure_id)
            || responder_selector.is_some_and(|expected| expected != selector)
            || (index + 1 < pages.len() && unsigned.complete)
            || unsigned.envelopes.len() > usize::from(request.unsigned.limit)
        {
            return Err(());
        }
        if let (Some(cursor), Some(first)) = (
            prior_cursor,
            unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && first <= cursor
        {
            return Err(());
        }
        record_count = reserve_record_count(record_count, unsigned.envelopes.len())?;
        closure_id = Some(unsigned.closure_id);
        responder_selector = Some(selector);
        prior_cursor = unsigned.next_cursor;
    }
    Ok(())
}

fn reserve_record_count(current: usize, additional: usize) -> Result<usize, ()> {
    current
        .checked_add(additional)
        .filter(|count| *count <= MAX_PEER_GOVERNANCE_RECORDS)
        .ok_or(())
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceServiceError {
    #[error("peer-governance application rejected or cannot serve the request")]
    Rejected,
    #[error("peer-governance initiator EndpointId does not match the connection")]
    EndpointMismatch,
    #[error("peer-governance service produced invalid pagination")]
    InvalidPagination,
    #[error("peer-governance response exceeds the aggregate framed-byte budget")]
    ResponseTooLarge,
    #[error("peer-governance exchange deadline elapsed")]
    Timeout,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error(transparent)]
    Body(#[from] hub_core::peer_governance_exchange::PeerGovernanceExchangeError),
    #[error("peer-governance manifest authority pages do not match carrier")]
    InvalidAuthority,
    #[error("peer-governance exchange deadline elapsed")]
    Timeout,
    #[error("peer-governance response pagination is invalid")]
    InvalidPagination,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_governance_response_cap_and_preflight_fail_closed() {
        let mut inbound = AuthorityExchangeFrameBudget::new(MAX_PEER_GOVERNANCE_RESPONSE_BYTES);
        inbound
            .reserve_frame_bytes(MAX_PEER_GOVERNANCE_RESPONSE_BYTES - 1)
            .unwrap();
        assert_eq!(
            inbound.reserve_frame_bytes(2).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(inbound.used_bytes(), MAX_PEER_GOVERNANCE_RESPONSE_BYTES - 1);
        assert_eq!(MAX_PEER_GOVERNANCE_RESPONSE_BYTES, 64 * 1024 * 1024);
        assert_eq!(
            reserve_wire_bytes(
                MAX_PEER_GOVERNANCE_RESPONSE_BYTES - FRAME_HEADER_LEN,
                0,
                MAX_PEER_GOVERNANCE_RESPONSE_BYTES,
            )
            .unwrap(),
            MAX_PEER_GOVERNANCE_RESPONSE_BYTES
        );
        assert_eq!(
            reserve_wire_bytes(
                MAX_PEER_GOVERNANCE_RESPONSE_BYTES - FRAME_HEADER_LEN,
                1,
                MAX_PEER_GOVERNANCE_RESPONSE_BYTES,
            )
            .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(
            reserve_wire_bytes(usize::MAX, 0, usize::MAX).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeArithmeticOverflow
        );
        assert_eq!(
            reserve_record_count(MAX_PEER_GOVERNANCE_RECORDS - 1, 1).unwrap(),
            MAX_PEER_GOVERNANCE_RECORDS
        );
        assert_eq!(
            reserve_record_count(MAX_PEER_GOVERNANCE_RECORDS, 1),
            Err(())
        );
        assert_eq!(reserve_record_count(usize::MAX, 1), Err(()));
    }

    #[test]
    fn peer_governance_production_deadline_covers_exact_admitted_exchange() {
        let policy = production_deadline_policy();
        assert!(
            policy
                .admitted_exchange_duration(
                    MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
                    MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
                )
                .unwrap()
                <= PEER_GOVERNANCE_EXCHANGE_HARD_MAX
        );
        assert_eq!(
            policy
                .admitted_exchange_duration(
                    MAX_PEER_GOVERNANCE_EXCHANGE_BYTES + 1,
                    MAX_PEER_GOVERNANCE_EXCHANGE_BYTES,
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
}
