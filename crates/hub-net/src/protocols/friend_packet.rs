use std::{future::Future, time::Duration};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    friend::{FriendPacketBody, ReceiptBody},
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    limits::{PACKET_BODY_BYTES, RECEIPT_CARRIER_BODY_BYTES},
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    message::MessageType,
};
use iroh::protocol::AcceptError;
use tokio::time::{Instant, timeout, timeout_at};

use crate::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AuthenticatedTransportPeer, AuthorityExchangeDeadline,
    AuthorityExchangeFrameBudget, AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError,
    HubConnectError, HubConnection, HubConnectionEvents, HubDialer, HubProtocol,
    HubProtocolHandler, HubStreamError, HubTransportDiagnosticEvent, HubTransportDiagnosticEvents,
    IrohEndpoint, IrohEndpointAddr, ProtocolLimits, ProtocolResourceError,
    read_frame_with_authority_exchange_admission, read_frame_with_authority_exchange_budget,
    write_frame_until,
};

use super::friend_request::{FriendReceipt, ManifestAuthorityPageReader};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PACKET_FRAME_BYTES: u64 = FRAME_HEADER_LEN as u64 + PACKET_BODY_BYTES as u64;
const MAX_RECEIPT_FRAME_BYTES: u64 = FRAME_HEADER_LEN as u64 + RECEIPT_CARRIER_BODY_BYTES as u64;
const MAX_FRIEND_PACKET_REQUEST_BYTES: u64 =
    MAX_PACKET_FRAME_BYTES + AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
const MAX_FRIEND_PACKET_RESPONSE_BYTES: u64 =
    MAX_RECEIPT_FRAME_BYTES + AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
const MAX_FRIEND_PACKET_EXCHANGE_BYTES: u64 =
    MAX_FRIEND_PACKET_REQUEST_BYTES + MAX_FRIEND_PACKET_RESPONSE_BYTES;

#[derive(Clone, Debug)]
pub struct FriendPacketClient {
    dialer: HubDialer,
    deadline_policy: AuthorityExchangePolicy,
}

impl FriendPacketClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket),
            deadline_policy: AuthorityExchangePolicy::default(),
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket),
            deadline_policy,
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket)
                .with_connection_events(connection_events),
            deadline_policy: AuthorityExchangePolicy::default(),
        }
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendPacketBody,
    ) -> Result<FriendReceipt, FriendPacketClientError> {
        self.send_with_authority_pages(endpoint, destination, body, &[])
            .await
    }

    pub async fn send_with_authority_pages(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendPacketBody,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<FriendReceipt, FriendPacketClientError> {
        let request_wire_bytes = encoded_packet_request_bytes(body, authority_pages)?;
        let (connection, stream) = timeout(self.dialer.limits().post_alpn_accept_timeout, async {
            let connection = self.dialer.connect(endpoint, destination).await?;
            let stream = connection.open_bi().await?;
            Ok::<_, FriendPacketClientError>((connection, stream))
        })
        .await
        .map_err(|_| FriendPacketClientError::Timeout)??;
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)?;
        let result =
            exchange_friend_packet(stream, body, authority_pages, request_wire_bytes, deadline)
                .await;
        connection.close(0u8.into(), b"friend packet complete");
        result
    }
}

impl Default for FriendPacketClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_friend_packet(
    mut stream: crate::HubBiStream,
    body: &FriendPacketBody,
    authority_pages: &[ManifestAuthorityPage],
    request_wire_bytes: u64,
    deadline: AuthorityExchangeDeadline,
) -> Result<FriendReceipt, FriendPacketClientError> {
    let request_deadline =
        deadline.cumulative_deadline(request_wire_bytes, MAX_FRIEND_PACKET_EXCHANGE_BYTES)?;
    write_wire_value_until(&mut stream, body, deadline, request_deadline).await?;
    write_authority_pages_until(
        &mut stream,
        &body.sender_manifest_governance_proof,
        authority_pages,
        deadline,
        request_deadline,
    )
    .await?;
    stream.finish_request()?;

    let receipt_body_deadline = deadline.cumulative_deadline(
        checked_add_wire_bytes(request_wire_bytes, MAX_RECEIPT_FRAME_BYTES)?,
        MAX_FRIEND_PACKET_EXCHANGE_BYTES,
    )?;
    let mut response_budget = AuthorityExchangeFrameBudget::new(
        usize::try_from(MAX_FRIEND_PACKET_RESPONSE_BYTES)
            .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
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
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let response_authority_allowance =
        committed_authority_wire_allowance(&body.receiver_manifest_governance_proof)?;
    let response_wire_allowance =
        checked_add_wire_bytes(receipt_frame_bytes, response_authority_allowance)?;
    if response_wire_allowance > MAX_FRIEND_PACKET_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    let total_wire_allowance = checked_add_wire_bytes(request_wire_bytes, response_wire_allowance)?;
    let response_deadline =
        deadline.cumulative_deadline(total_wire_allowance, MAX_FRIEND_PACKET_EXCHANGE_BYTES)?;
    let authority_pages = read_receipt_authority_pages(
        &mut stream,
        &body.receiver_manifest_governance_proof,
        deadline,
        response_deadline,
        &mut response_budget,
    )
    .await?;
    timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| FriendPacketClientError::Timeout)??;
    Ok(FriendReceipt {
        body,
        authority_pages,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error("friend packet exchange deadline elapsed")]
    Timeout,
}

pub trait FriendPacketService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<FriendReceipt, FriendPacketServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendPacketHandler<S> {
    service: S,
    deadline_policy: AuthorityExchangePolicy,
    diagnostics: Option<HubTransportDiagnosticEvents>,
}

impl<S> FriendPacketHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            deadline_policy: AuthorityExchangePolicy::default(),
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

impl<S: FriendPacketService> HubProtocolHandler for FriendPacketHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = match timeout(
            ProtocolLimits::for_protocol(HubProtocol::FriendPacket).post_alpn_accept_timeout,
            connection.accept_bi(),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                self.emit(HubTransportDiagnosticEvent::transport_error(
                    HubProtocol::FriendPacket,
                ));
                return Err(AcceptError::from_err(error));
            }
            Err(_) => {
                let error = FrameIoError::ReadTimeout;
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendPacket,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let packet_body_deadline = deadline
            .cumulative_deadline(MAX_PACKET_FRAME_BYTES, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            usize::try_from(MAX_FRIEND_PACKET_REQUEST_BYTES).map_err(AcceptError::from_err)?,
        );
        let frame = match read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::Packet],
            first_request_deadline,
            packet_body_deadline,
            deadline,
            &mut request_budget,
        )
        .await
        {
            Ok(frame) => frame,
            Err(error) => {
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendPacket,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let byte_count = u64::try_from(frame.body().len()).unwrap_or(u64::MAX);
        let body: FriendPacketBody = match frame.decode() {
            Ok(body) => body,
            Err(error) => {
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendPacket,
                    &error,
                    byte_count,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let request_authority_allowance =
            committed_authority_wire_allowance(&body.sender_manifest_governance_proof)
                .map_err(AcceptError::from_err)?;
        let request_wire_allowance = checked_add_wire_bytes(
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?,
            request_authority_allowance,
        )
        .map_err(AcceptError::from_err)?;
        let request_deadline = deadline
            .cumulative_deadline(request_wire_allowance, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let mut authority_admission = connection.authority_transfer_resources().begin_transfer();
        let authority_pages = timeout_at(
            request_deadline,
            read_request_authority_pages(
                &mut stream,
                &body.sender_manifest_governance_proof,
                deadline,
                request_deadline,
                &mut request_budget,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        timeout_at(request_deadline, stream.require_request_end(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
            .map_err(AcceptError::from_err)?;

        let request_wire_bytes =
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?;
        let service_deadline = deadline
            .cumulative_deadline(request_wire_bytes, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let receipt = timeout_at(
            service_deadline,
            timeout(
                self.deadline_policy.service_allowance(),
                self.service.handle(peer, body, authority_pages),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
        .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        let response_wire_bytes =
            encoded_receipt_response_bytes(&receipt.body, &receipt.authority_pages)
                .map_err(AcceptError::from_err)?;
        let total_wire_bytes = checked_add_wire_bytes(request_wire_bytes, response_wire_bytes)
            .map_err(AcceptError::from_err)?;
        let response_deadline = deadline
            .cumulative_deadline(total_wire_bytes, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        write_wire_value_until(&mut stream, &receipt.body, deadline, response_deadline)
            .await
            .map_err(AcceptError::from_err)?;
        write_authority_pages_until(
            &mut stream,
            &receipt.body.receiver_manifest_governance_proof,
            &receipt.authority_pages,
            deadline,
            response_deadline,
        )
        .await
        .map_err(AcceptError::from_err)?;
        timeout_at(response_deadline, stream.finish_response(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
            .map_err(AcceptError::from_err)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketServiceError {
    #[error("friend packet application rejected the packet: {0}")]
    Rejected(&'static str),
    #[error("friend packet exchange deadline elapsed")]
    Timeout,
}

fn encoded_packet_request_bytes(
    body: &FriendPacketBody,
    authority_pages: &[ManifestAuthorityPage],
) -> Result<u64, FrameIoError> {
    validate_authority_pages(&body.sender_manifest_governance_proof, authority_pages)?;
    let body_bytes = encoded_wire_frame_bytes(body)?;
    let authority_bytes = encoded_authority_pages_bytes(authority_pages)?;
    let total = checked_add_wire_bytes(body_bytes, authority_bytes)?;
    if total > MAX_FRIEND_PACKET_REQUEST_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn encoded_receipt_response_bytes(
    body: &ReceiptBody,
    authority_pages: &[ManifestAuthorityPage],
) -> Result<u64, FrameIoError> {
    validate_authority_pages(&body.receiver_manifest_governance_proof, authority_pages)?;
    let body_bytes = encoded_wire_frame_bytes(body)?;
    let authority_bytes = encoded_authority_pages_bytes(authority_pages)?;
    let total = checked_add_wire_bytes(body_bytes, authority_bytes)?;
    if total > MAX_FRIEND_PACKET_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn encoded_authority_pages_bytes(
    authority_pages: &[ManifestAuthorityPage],
) -> Result<u64, FrameIoError> {
    let mut total = 0_u64;
    for page in authority_pages {
        total = checked_add_wire_bytes(total, encoded_wire_frame_bytes(page)?)?;
    }
    Ok(total)
}

fn encoded_wire_frame_bytes<T: WireBody>(value: &T) -> Result<u64, FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    let bytes = FRAME_HEADER_LEN
        .checked_add(body.len())
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    u64::try_from(bytes)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow.into())
}

fn committed_authority_wire_allowance(
    authority: &ManifestAuthorityCarrier,
) -> Result<u64, FrameIoError> {
    authority
        .validate_shape()
        .map_err(|_| invalid_authority_pages())?;
    if !authority.requires_pages() {
        return Ok(0);
    }
    let closure_bytes = u64::from(
        authority
            .binding
            .unsigned
            .commitment
            .aggregate_closure_byte_count,
    );
    let allowance = closure_bytes
        .checked_mul(2)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let one_page_allowance = closure_bytes
        .checked_add(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES as u64)
        .and_then(|bytes| bytes.checked_add(FRAME_HEADER_LEN as u64))
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let allowance = allowance.max(one_page_allowance);
    if allowance > AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(allowance)
}

fn checked_add_wire_bytes(left: u64, right: u64) -> Result<u64, ProtocolResourceError> {
    left.checked_add(right)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
}

fn validate_authority_pages(
    authority: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
) -> Result<(), FrameIoError> {
    if authority.requires_pages() == pages.is_empty() {
        return Err(invalid_authority_pages());
    }
    if pages.is_empty() {
        return Ok(());
    }
    let mut reader = ManifestAuthorityPageReader::new(authority)?;
    let mut complete = false;
    for page in pages {
        complete = reader.accept(page)?;
    }
    if !complete {
        return Err(invalid_authority_pages());
    }
    hub_core::manifest_authority::assemble_manifest_authority_pages(authority, pages)
        .map_err(|_| invalid_authority_pages())?;
    Ok(())
}

async fn write_wire_value_until<T: WireBody>(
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
        MAX_FRIEND_PACKET_EXCHANGE_BYTES,
        phase_deadline,
    )?;
    write_frame_until(stream.send_mut(), T::MESSAGE_TYPE, &body, frame_deadline).await
}

async fn write_authority_pages_until(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    validate_authority_pages(authority, pages)?;
    for page in pages {
        write_wire_value_until(stream, page, deadline, phase_deadline).await?;
    }
    Ok(())
}

async fn read_receipt_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_FRIEND_PACKET_RESPONSE_BYTES,
            phase_deadline,
        )?;
        let page: ManifestAuthorityPage = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::ManifestAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
        )
        .await?
        .decode()?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| invalid_authority_pages())?;
            return Ok(pages);
        }
    }
}

async fn read_request_authority_pages(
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
    let mut reader = ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_FRIEND_PACKET_REQUEST_BYTES,
            phase_deadline,
        )?;
        let page: ManifestAuthorityPage = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[MessageType::ManifestAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            admission,
        )
        .await?
        .decode()?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| invalid_authority_pages())?;
            return Ok(pages);
        }
    }
}

fn invalid_authority_pages() -> FrameIoError {
    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
        body_name: "friend-packet-manifest-authority-pages-v1",
        error: hub_core::codec::CanonicalShapeError::new(
            "manifest authority pages do not match carrier",
        ),
    })
}
