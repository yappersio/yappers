use std::future::Future;

use hub_core::{
    codec::encode_canonical_body,
    frame::FRAME_HEADER_LEN,
    friend::{FriendDecisionBody, FriendRequestBody, ReceiptBody},
    governance::GovernanceEnvelope,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
    limits::{
        ARTIFACT_AUTHORITY_SESSION_BYTES, FRIEND_DECISION_BODY_BYTES, RECEIPT_CARRIER_BODY_BYTES,
    },
    manifest_authority::{
        MAX_MANIFEST_AUTHORITY_PAGES, ManifestAuthorityCarrier, ManifestAuthorityPage,
    },
    message::MessageType,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityPage, ArtifactAuthorityPagePlan,
        FinalizedArtifactAuthorityEvidence,
    },
};
use iroh::protocol::AcceptError;
use tokio::time::{Instant, timeout, timeout_at};

use crate::resources::ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT;
#[cfg(test)]
use crate::resources::AUTHORITY_TRANSFER_HARD_MAX;
use crate::{
    AuthenticatedTransportPeer, AuthorityExchangeDeadline, AuthorityExchangeFrameBudget,
    AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError, HubBiStream, HubConnectError,
    HubConnection, HubConnectionEvents, HubDialer, HubProtocol, HubProtocolHandler, HubStreamError,
    HubTransportDiagnosticEvent, HubTransportDiagnosticEvents, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, ProtocolResourceError, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_frame_until,
};

use super::connection_pool::CONNECTION_IDLE_TIMEOUT;

use super::artifact_authority::{InboundArtifactAuthority, OutboundArtifactAuthority};
mod request;
use request::ResponseGuard;

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
const MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_FRIEND_CONTROL_FRAME_BYTES: u64 =
    FRAME_HEADER_LEN as u64 + FRIEND_DECISION_BODY_BYTES as u64;
const MAX_RECEIPT_FRAME_BYTES: u64 = FRAME_HEADER_LEN as u64 + RECEIPT_CARRIER_BODY_BYTES as u64;
const MAX_FRIEND_REQUEST_REQUEST_BYTES: u64 =
    MAX_FRIEND_CONTROL_FRAME_BYTES + ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT;
const MAX_FRIEND_REQUEST_RESPONSE_BYTES: u64 =
    MAX_RECEIPT_FRAME_BYTES + ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT;
const MAX_FRIEND_REQUEST_EXCHANGE_BYTES: u64 = ARTIFACT_AUTHORITY_SESSION_BYTES as u64;

#[cfg(test)]
const fn friend_request_exchange_timeout(_: ProtocolLimits) -> std::time::Duration {
    AUTHORITY_TRANSFER_HARD_MAX
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FriendControlBody {
    Request(FriendRequestBody),
    Decision(Box<FriendDecisionBody>),
}

impl FriendControlBody {
    /// Holds the larger receipt-bearing decision without inflating every R carrier.
    pub fn decision(body: FriendDecisionBody) -> Self {
        Self::Decision(Box::new(body))
    }
    #[must_use]
    /// Only decisions carry packet artifact authority. A request is the signed R itself.
    pub const fn authority(&self) -> Option<&ArtifactAuthorityCarrier> {
        match self {
            Self::Request(_) => None,
            Self::Decision(body) => Some(&body.authority),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FriendReceipt {
    pub body: ReceiptBody,
    pub authority: FinalizedArtifactAuthorityEvidence,
}

#[derive(Debug)]
pub struct PreparedFriendReceipt {
    pub body: ReceiptBody,
    pub authority_plan: ArtifactAuthorityPagePlan,
}

#[derive(Clone, Debug)]
pub struct FriendRequestClient {
    dialer: HubDialer,
    deadline_policy: AuthorityExchangePolicy,
}

impl FriendRequestClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest),
            deadline_policy: crate::resources::artifact_authority_exchange_policy(),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest)
                .with_connection_events(connection_events),
            deadline_policy: crate::resources::artifact_authority_exchange_policy(),
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest),
            deadline_policy,
        }
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendControlBody,
        authority_plan: &ArtifactAuthorityPagePlan,
    ) -> Result<FriendReceipt, FriendRequestClientError> {
        let carrier = body
            .authority()
            .ok_or(FriendRequestClientError::WrongCarrier)?;
        let outbound = OutboundArtifactAuthority::new(carrier, authority_plan)?;
        let request_wire_bytes =
            encoded_friend_control_request_bytes(body, outbound.exact_framed_bytes())?;
        let destination_id = destination.id;
        let (connection, stream) = timeout(self.dialer.limits().post_alpn_accept_timeout, async {
            let connection = self.dialer.connect(endpoint, destination).await?;
            let stream = connection.open_bi().await?;
            Ok::<_, FriendRequestClientError>((connection, stream))
        })
        .await
        .map_err(|_| FriendRequestClientError::Timeout)??;
        let mut authority_admission = connection.begin_authority_transfer();
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(FrameIoError::from)?;
        let result = exchange_friend_control(
            stream,
            body,
            outbound,
            request_wire_bytes,
            deadline,
            &mut authority_admission,
        )
        .await;
        drop(authority_admission);
        if result.is_ok() {
            crate::connection_observer::tag_unverified_endpoint_purpose(
                destination_id,
                crate::connection_observer::ConnectionPurpose::friend_request(),
            );
        }
        connection.close(0u8.into(), b"friend control complete");
        result
    }
}

impl Default for FriendRequestClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_friend_control(
    mut stream: crate::HubBiStream,
    body: &FriendControlBody,
    mut outbound: OutboundArtifactAuthority<'_>,
    request_wire_bytes: u64,
    deadline: AuthorityExchangeDeadline,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<FriendReceipt, FriendRequestClientError> {
    let request_deadline = deadline
        .cumulative_deadline(request_wire_bytes, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
        .map_err(FrameIoError::from)?;
    write_friend_control_until(&mut stream, body, deadline, request_deadline).await?;
    write_artifact_authority_pages_until(&mut stream, &mut outbound, deadline, request_deadline)
        .await?;
    stream.finish_request()?;

    let receipt_body_deadline = deadline
        .cumulative_deadline(
            checked_add_wire_bytes(request_wire_bytes, MAX_RECEIPT_FRAME_BYTES)
                .map_err(FrameIoError::from)?,
            MAX_FRIEND_REQUEST_EXCHANGE_BYTES,
        )
        .map_err(FrameIoError::from)?;
    let mut response_budget = AuthorityExchangeFrameBudget::new(
        usize::try_from(MAX_FRIEND_REQUEST_RESPONSE_BYTES)
            .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
            .map_err(FrameIoError::from)?,
    );
    let body: ReceiptBody = read_frame_with_authority_exchange_budget(
        stream.recv_mut(),
        &[MessageType::Receipt],
        request_deadline,
        receipt_body_deadline,
        deadline,
        &mut response_budget,
    )
    .await?
    .decode()?;
    let receipt_frame_bytes = u64::try_from(response_budget.used_bytes())
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
        .map_err(FrameIoError::from)?;
    let response_allowance = committed_authority_wire_allowance(&body.authority)?;
    let response_wire_allowance = checked_add_wire_bytes(receipt_frame_bytes, response_allowance)
        .map_err(FrameIoError::from)?;
    if response_wire_allowance > MAX_FRIEND_REQUEST_RESPONSE_BYTES {
        return Err(FrameIoError::from(ProtocolResourceError::AuthorityExchangeByteLimit).into());
    }
    let total_wire_allowance = checked_add_wire_bytes(request_wire_bytes, response_wire_allowance)
        .map_err(FrameIoError::from)?;
    let response_deadline = deadline
        .cumulative_deadline(total_wire_allowance, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
        .map_err(FrameIoError::from)?;
    let inbound = read_receipt_artifact_authority_pages(
        &mut stream,
        &body.authority,
        deadline,
        response_deadline,
        &mut response_budget,
        authority_admission,
    )
    .await?;
    timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| FriendRequestClientError::Timeout)??;
    let authority = inbound.accept_eof_and_finalize()?;
    Ok(FriendReceipt { body, authority })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestClientError {
    /// Packet-free first contact uses send_request, whose completion has no receipt.
    #[error("this friend control path requires a decision carrier")]
    WrongCarrier,
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error("friend control exchange deadline elapsed")]
    Timeout,
}

pub trait FriendRequestService: Send + Sync + std::fmt::Debug + 'static {
    /// Durably stages/deduplicates the exact signed request before clean response EOF.
    /// This grants no contact consent, capability or outward receipt.
    fn stage_request(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendRequestBody,
    ) -> impl Future<Output = Result<(), FriendRequestServiceError>> + Send;
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> impl Future<Output = Result<PreparedFriendReceipt, FriendRequestServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendRequestHandler<S> {
    service: S,
    limits: ProtocolLimits,
    deadline_policy: AuthorityExchangePolicy,
    diagnostics: Option<HubTransportDiagnosticEvents>,
}

impl<S> FriendRequestHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendRequest),
            deadline_policy: crate::resources::artifact_authority_exchange_policy(),
            diagnostics: None,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(mut self, deadline_policy: AuthorityExchangePolicy) -> Self {
        self.deadline_policy = deadline_policy;
        self
    }

    #[must_use]
    pub fn with_diagnostics(mut self, diagnostics: HubTransportDiagnosticEvents) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    fn emit(&self, event: HubTransportDiagnosticEvent) {
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.emit(event);
        }
    }
}

impl<S: FriendRequestService> HubProtocolHandler for FriendRequestHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        crate::connection_observer::tag_unverified_endpoint_purpose(
            connection.remote_id(),
            crate::connection_observer::ConnectionPurpose::friend_request(),
        );
        let stream = match tokio::time::timeout(
            self.limits.frame_read_timeout,
            connection.accept_bi(),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                self.emit(HubTransportDiagnosticEvent::transport_error(
                    HubProtocol::FriendRequest,
                ));
                return Err(AcceptError::from_err(error));
            }
            Err(_) => {
                let error = FrameIoError::ReadTimeout;
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendRequest,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?
            // 0.0.3 review A5: a stream that sends nothing holds a stranger's place for one
            // frame's read time, not the whole 60 s service allowance.
            .min(tokio::time::Instant::now() + self.limits.frame_read_timeout);
        self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
            .await?;
        loop {
            match timeout(CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                Ok(Ok(stream)) => {
                    let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
                        .map_err(AcceptError::from_err)?;
                    let first_request_deadline = deadline
                        .cumulative_deadline(0, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
                        .map_err(AcceptError::from_err)?
                        .min(tokio::time::Instant::now() + self.limits.frame_read_timeout);
                    self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
                        .await?;
                }
                // A stream past the limit was refused; the connection stays.
                Ok(Err(HubStreamError::Resource(_))) => continue,
                // The client closed the connection: the normal end.
                Ok(Err(_)) => return Ok(()),
                Err(_) => {
                    connection.close(0u8.into(), b"friend request idle");
                    return Ok(());
                }
            }
        }
    }
}

impl<S: FriendRequestService> FriendRequestHandler<S> {
    /// Serves one friend request or decision and its receipt.
    async fn serve_stream(
        &self,
        connection: &HubConnection,
        peer: AuthenticatedTransportPeer,
        stream: HubBiStream,
        deadline: AuthorityExchangeDeadline,
        first_request_deadline: Instant,
    ) -> Result<(), AcceptError> {
        // Dropping a QUIC send stream may otherwise implicitly finish it. A failed
        // or cancelled stage must reset, never look like approved empty completion.
        let mut stream = ResponseGuard::new(stream);
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            usize::try_from(MAX_FRIEND_REQUEST_REQUEST_BYTES).map_err(AcceptError::from_err)?,
        );
        let frame = match read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::FriendRequest, MessageType::FriendDecision],
            first_request_deadline,
            deadline.hard_deadline(),
            deadline,
            &mut request_budget,
        )
        .await
        {
            Ok(frame) => frame,
            Err(error) => {
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendRequest,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let byte_count = u64::try_from(frame.body().len()).unwrap_or(u64::MAX);
        let body = match frame.header().message_type() {
            MessageType::FriendRequest => match frame.decode() {
                Ok(body) => FriendControlBody::Request(body),
                Err(error) => {
                    self.emit(HubTransportDiagnosticEvent::frame_error(
                        HubProtocol::FriendRequest,
                        &error,
                        byte_count,
                    ));
                    return Err(AcceptError::from_err(error));
                }
            },
            MessageType::FriendDecision => match frame.decode() {
                Ok(body) => FriendControlBody::decision(body),
                Err(error) => {
                    self.emit(HubTransportDiagnosticEvent::frame_error(
                        HubProtocol::FriendRequest,
                        &error,
                        byte_count,
                    ));
                    return Err(AcceptError::from_err(error));
                }
            },
            _ => {
                self.emit(HubTransportDiagnosticEvent {
                    protocol: HubProtocol::FriendRequest,
                    outcome: crate::HubTransportDiagnosticOutcome::Malformed,
                    byte_count,
                });
                return Err(AcceptError::from_err(
                    FriendRequestServiceError::WrongMessage,
                ));
            }
        };
        if let FriendControlBody::Request(body) = body {
            request::receive(
                self,
                peer,
                &mut stream,
                body,
                deadline,
                request_budget.used_bytes(),
            )
            .await?;
            stream.complete();
            return Ok(());
        }
        let carrier = body
            .authority()
            .ok_or_else(|| AcceptError::from_err(FriendRequestServiceError::WrongMessage))?;
        let request_authority_allowance =
            committed_authority_wire_allowance(carrier).map_err(AcceptError::from_err)?;
        let request_wire_allowance = checked_add_wire_bytes(
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?,
            request_authority_allowance,
        )
        .map_err(AcceptError::from_err)?;
        let request_deadline = deadline
            .cumulative_deadline(request_wire_allowance, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let mut authority_admission = connection.begin_authority_transfer();
        let inbound = timeout_at(
            request_deadline,
            read_request_artifact_authority_pages(
                &mut stream,
                carrier,
                deadline,
                request_deadline,
                &mut request_budget,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(AcceptError::from_err)?;
        timeout_at(request_deadline, stream.require_request_end(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
            .map_err(AcceptError::from_err)?;
        let authority = inbound
            .accept_eof_and_finalize()
            .map_err(AcceptError::from_err)?;
        let request_wire_bytes =
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?;
        let service_deadline = deadline
            .cumulative_deadline(request_wire_bytes, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let receipt = timeout_at(
            service_deadline,
            timeout(
                self.deadline_policy.service_allowance(),
                self.service.handle(peer, body, authority),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(AcceptError::from_err)?;
        let mut outbound =
            OutboundArtifactAuthority::new(&receipt.body.authority, &receipt.authority_plan)
                .map_err(AcceptError::from_err)?;
        let response_wire_bytes =
            encoded_receipt_response_bytes(&receipt.body, outbound.exact_framed_bytes())
                .map_err(AcceptError::from_err)?;
        let total_wire_bytes = checked_add_wire_bytes(request_wire_bytes, response_wire_bytes)
            .map_err(AcceptError::from_err)?;
        let response_deadline = deadline
            .cumulative_deadline(total_wire_bytes, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        write_wire_value_until(&mut stream, &receipt.body, deadline, response_deadline)
            .await
            .map_err(AcceptError::from_err)?;
        write_artifact_authority_pages_until(
            &mut stream,
            &mut outbound,
            deadline,
            response_deadline,
        )
        .await
        .map_err(AcceptError::from_err)?;
        let finish_timeout = response_deadline.saturating_duration_since(Instant::now());
        timeout_at(response_deadline, stream.finish_response(finish_timeout))
            .await
            .map_err(|_| AcceptError::from_err(FrameIoError::WriteTimeout))?
            .map_err(AcceptError::from_err)?;
        stream.complete();
        Ok(())
    }
}

async fn read_receipt_artifact_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ArtifactAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: &mut AuthorityTransferPermit,
) -> Result<InboundArtifactAuthority, FrameIoError> {
    let mut inbound = InboundArtifactAuthority::new(authority)?;
    while !inbound.pages_complete() {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_FRIEND_REQUEST_RESPONSE_BYTES,
            phase_deadline,
        )?;
        let page: ArtifactAuthorityPage = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[MessageType::ArtifactAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            admission,
        )
        .await?
        .decode()?;
        inbound.accept_page(&page)?;
    }
    Ok(inbound)
}

async fn read_request_artifact_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ArtifactAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: &mut AuthorityTransferPermit,
) -> Result<InboundArtifactAuthority, FrameIoError> {
    let mut inbound = InboundArtifactAuthority::new(authority)?;
    while !inbound.pages_complete() {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_FRIEND_REQUEST_REQUEST_BYTES,
            phase_deadline,
        )?;
        let page: ArtifactAuthorityPage = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[MessageType::ArtifactAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            admission,
        )
        .await?
        .decode()?;
        inbound.accept_page(&page)?;
    }
    Ok(inbound)
}

fn encoded_friend_control_request_bytes(
    body: &FriendControlBody,
    authority_bytes: u64,
) -> Result<u64, FrameIoError> {
    validate_outbound_authority_bytes(authority_bytes)?;
    let body_bytes = match body {
        FriendControlBody::Request(body) => encoded_wire_frame_bytes(body)?,
        FriendControlBody::Decision(body) => encoded_wire_frame_bytes(body.as_ref())?,
    };
    let total = checked_add_wire_bytes(body_bytes, authority_bytes)?;
    if total > MAX_FRIEND_REQUEST_REQUEST_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn encoded_receipt_response_bytes(
    body: &ReceiptBody,
    authority_bytes: u64,
) -> Result<u64, FrameIoError> {
    validate_outbound_authority_bytes(authority_bytes)?;
    let total = checked_add_wire_bytes(encoded_wire_frame_bytes(body)?, authority_bytes)?;
    if total > MAX_FRIEND_REQUEST_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn encoded_wire_frame_bytes<T: hub_core::codec::WireBody>(value: &T) -> Result<u64, FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    let bytes = FRAME_HEADER_LEN
        .checked_add(body.len())
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    u64::try_from(bytes)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow.into())
}

fn committed_authority_wire_allowance(
    authority: &ArtifactAuthorityCarrier,
) -> Result<u64, FrameIoError> {
    authority
        .validate_shape()
        .map_err(|_| super::artifact_authority::invalid_artifact_authority())?;
    let allowance =
        hub_core::sender_authority::proofless_artifact_authority_page_wire_allowance(authority)
            .map_err(|_| super::artifact_authority::invalid_artifact_authority())?;
    if allowance > ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(allowance)
}

fn checked_add_wire_bytes(left: u64, right: u64) -> Result<u64, ProtocolResourceError> {
    left.checked_add(right)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
}

fn validate_outbound_authority_bytes(authority_bytes: u64) -> Result<(), FrameIoError> {
    if authority_bytes > ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(())
}

#[cfg(test)]
mod outbound_authority_byte_tests {
    use super::{ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT, validate_outbound_authority_bytes};

    #[test]
    fn outbound_authority_bytes_have_no_body_slack() {
        assert!(validate_outbound_authority_bytes(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT).is_ok());
        assert!(
            validate_outbound_authority_bytes(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT + 1).is_err()
        );
    }
}

async fn write_friend_control_until(
    stream: &mut crate::HubBiStream,
    body: &FriendControlBody,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    match body {
        FriendControlBody::Request(body) => {
            write_wire_value_until(stream, body, deadline, phase_deadline).await
        }
        FriendControlBody::Decision(body) => {
            write_wire_value_until(stream, body.as_ref(), deadline, phase_deadline).await
        }
    }
}

async fn write_wire_value_until<T: hub_core::codec::WireBody>(
    stream: &mut crate::HubBiStream,
    value: &T,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    let frame_bytes = FRAME_HEADER_LEN
        .checked_add(body.len())
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let frame_bytes = u64::try_from(frame_bytes)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let frame_deadline = deadline.frame_deadline(
        Instant::now(),
        frame_bytes,
        MAX_FRIEND_REQUEST_EXCHANGE_BYTES,
        phase_deadline,
    )?;
    write_frame_until(stream.send_mut(), T::MESSAGE_TYPE, &body, frame_deadline).await
}

async fn write_artifact_authority_pages_until(
    stream: &mut crate::HubBiStream,
    outbound: &mut OutboundArtifactAuthority<'_>,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    while let Some(page) = outbound.next_page()? {
        write_wire_value_until(stream, &page, deadline, phase_deadline).await?;
    }
    Ok(())
}

pub(crate) struct ManifestAuthorityPageReader<'a> {
    authority: &'a ManifestAuthorityCarrier,
    page_index: u32,
    record_count: usize,
    closure_bytes: usize,
    session_bytes: usize,
    prior_cursor: Option<hub_core::ids::GovernanceOpId>,
    complete: bool,
}

impl<'a> ManifestAuthorityPageReader<'a> {
    pub(crate) fn new(authority: &'a ManifestAuthorityCarrier) -> Result<Self, FrameIoError> {
        authority
            .validate_shape()
            .map_err(|_| invalid_authority_pages())?;
        Ok(Self {
            authority,
            page_index: 0,
            record_count: 0,
            closure_bytes: 0,
            session_bytes: 0,
            prior_cursor: None,
            complete: false,
        })
    }

    pub(crate) fn accept(&mut self, page: &ManifestAuthorityPage) -> Result<bool, FrameIoError> {
        if self.complete || self.page_index as usize >= MAX_MANIFEST_AUTHORITY_PAGES {
            return Err(invalid_authority_pages());
        }
        page.validate_shape()
            .map_err(|_| invalid_authority_pages())?;
        let commitment = &self.authority.binding.unsigned.commitment;
        if page.binding_id != self.authority.binding.binding_id
            || page.commitment != *commitment
            || page.page_index != self.page_index
        {
            return Err(invalid_authority_pages());
        }
        let first = page
            .envelopes
            .as_slice()
            .first()
            .expect("validated authority page is non-empty")
            .unsigned
            .governance_op_id;
        if self.prior_cursor.is_some_and(|cursor| cursor >= first) {
            return Err(invalid_authority_pages());
        }
        let record_count = self
            .record_count
            .checked_add(page.envelopes.len())
            .filter(|count| *count <= commitment.operation_count as usize)
            .ok_or_else(invalid_authority_pages)?;
        let closure_bytes = reserve_authority_closure_bytes(
            self.closure_bytes,
            page.envelopes.as_slice(),
            commitment.aggregate_closure_byte_count as usize,
        )?;
        let session_bytes =
            reserve_authority_session_bytes(self.session_bytes, authority_page_frame_bytes(page)?)?;
        let exact_claims = record_count == commitment.operation_count as usize
            && closure_bytes == commitment.aggregate_closure_byte_count as usize;
        if page.complete != exact_claims {
            return Err(invalid_authority_pages());
        }

        self.page_index = self
            .page_index
            .checked_add(1)
            .ok_or_else(invalid_authority_pages)?;
        self.record_count = record_count;
        self.closure_bytes = closure_bytes;
        self.session_bytes = session_bytes;
        self.prior_cursor = page.next_cursor;
        self.complete = page.complete;
        Ok(self.complete)
    }
}

fn reserve_authority_closure_bytes(
    current: usize,
    envelopes: &[GovernanceEnvelope],
    claimed: usize,
) -> Result<usize, FrameIoError> {
    envelopes.iter().try_fold(current, |total, envelope| {
        let encoded = encode_canonical_body(envelope).map_err(FrameIoError::Canonical)?;
        total
            .checked_add(encoded.len())
            .filter(|next| {
                *next <= claimed
                    && *next <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
            })
            .ok_or_else(invalid_authority_pages)
    })
}

fn authority_page_frame_bytes(page: &ManifestAuthorityPage) -> Result<usize, FrameIoError> {
    FRAME_HEADER_LEN
        .checked_add(
            encode_canonical_body(page)
                .map_err(FrameIoError::Canonical)?
                .len(),
        )
        .ok_or_else(invalid_authority_pages)
}

fn reserve_authority_session_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, FrameIoError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES)
        .ok_or_else(invalid_authority_pages)
}

fn invalid_authority_pages() -> FrameIoError {
    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
        body_name: "manifest-authority-pages-v1",
        error: hub_core::codec::CanonicalShapeError::new(
            "manifest authority pages do not match carrier",
        ),
    })
}

#[cfg(test)]
mod authority_page_tests {

    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        governance::{
            DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs,
            GovernanceUnsigned, derive_governance_op_id,
        },
        ids::{AccountId, DeviceId, ManifestId, PacketId},
        manifest_authority::{
            ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
            ManifestAuthoritySubject, derive_manifest_authority_binding_id,
            derive_manifest_authority_evidence_set_hash,
        },
        wire::{Ed25519Signature, GovernanceActionKind, WireVersion},
    };

    use crate::{HubProtocol, ProtocolLimits, resources::AUTHORITY_TRANSFER_HARD_MAX};

    use super::{
        MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES, ManifestAuthorityPageReader,
        friend_request_exchange_timeout,
    };
    use hub_core::manifest_authority::MAX_MANIFEST_AUTHORITY_PAGES;

    const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);
    const MANIFEST: ManifestId = ManifestId::from_bytes([3; 32]);

    fn envelope() -> GovernanceEnvelope {
        let payload = DeviceRevokedWithLanesPayload {
            version: WireVersion::new(),
            device_id: DEVICE,
            device_generation: 1,
            frozen_seq: 0,
            frozen_head: None,
            relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            room_lane_map_root: None,
            revoked_at_ms: 1,
            ext: Default::default(),
        };
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: ACCOUNT,
            parents: BoundedVec::new(Vec::new()).unwrap(),
            logical_height: 0,
            action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        GovernanceEnvelope {
            signer: hub_core::governance::GovernanceSigner::Root,
            unsigned: GovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                id_body,
            },
            signature: Ed25519Signature::from_bytes([4; 64]),
        }
    }

    fn carrier_and_page() -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
        let envelope = envelope();
        let commitment = ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            target_manifest_id: MANIFEST,
            target_manifest_generation: 1,
            target_governance_heads: GovernanceRefs::new(vec![envelope.unsigned.governance_op_id])
                .unwrap(),
            evidence_set_hash: derive_manifest_authority_evidence_set_hash(
                ACCOUNT,
                std::slice::from_ref(&envelope),
            )
            .unwrap(),
            operation_count: 1,
            aggregate_closure_byte_count: encode_canonical_body(&envelope).unwrap().len() as u32,
        };
        let unsigned = ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Packet(PacketId::from_bytes([5; 32])),
            signer_device_id: DEVICE,
            signer_device_generation: 1,
            commitment: commitment.clone(),
        };
        let binding = ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([6; 64]),
        };
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        };
        let page = ManifestAuthorityPage {
            ext: Default::default(),
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        };
        (carrier, page)
    }

    #[test]
    fn pairing_authority_page_reader_rejects_malformed_selector_before_progress() {
        let (carrier, mut page) = carrier_and_page();
        page.binding_id = hub_core::ids::ManifestAuthorityBindingId::from_bytes([7; 32]);
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(reader.session_bytes, 0);
    }

    #[test]
    fn authority_page_reader_accepts_exact_closure() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();

        assert!(reader.accept(&page).unwrap());
        assert_eq!(reader.record_count, 1);
        assert!(reader.closure_bytes > 0);
        assert!(reader.session_bytes > reader.closure_bytes);
    }

    #[test]
    fn pairing_authority_page_reader_rejects_over_budget_before_progress() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();
        reader.session_bytes = MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES;

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(
            reader.session_bytes,
            MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES
        );
    }

    #[test]
    fn authority_page_reader_rejects_page_cap_before_buffering() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();
        reader.page_index = MAX_MANIFEST_AUTHORITY_PAGES as u32;

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(reader.session_bytes, 0);
    }

    /// The protocol's connection and frame deadlines are pinned in
    /// `resources`; the paged exchange runs under the authority hard cap.
    #[test]
    fn paged_friend_exchange_uses_the_authority_transfer_hard_cap() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);

        assert_eq!(
            friend_request_exchange_timeout(limits),
            AUTHORITY_TRANSFER_HARD_MAX
        );
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestServiceError {
    #[error("friend request handler received an invalid message type")]
    WrongMessage,
    #[error("friend request application rejected the request: {0}")]
    Rejected(&'static str),
}
