use std::{future::Future, sync::Arc, time::Duration};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    friend::{FriendPacketBody, ReceiptBody},
    limits::{ARTIFACT_AUTHORITY_SESSION_BYTES, RECEIPT_CARRIER_BODY_BYTES},
    message::MessageType,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityPage, ArtifactAuthorityPagePlan,
        FinalizedArtifactAuthorityEvidence, proofless_artifact_authority_page_wire_allowance,
    },
    wire::ReceiptStatus,
};
use iroh::protocol::AcceptError;
use n0_future::{FuturesUnordered, StreamExt};
use tokio::time::{Instant, timeout, timeout_at};

use crate::resources::ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT;
use crate::{
    AuthenticatedTransportPeer, AuthorityExchangeDeadline, AuthorityExchangeFrameBudget,
    AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError, HubBiStream, HubConnectError,
    HubConnection, HubConnectionEvents, HubDialer, HubProtocol, HubProtocolHandler, HubStreamError,
    HubTransportDiagnosticEvent, HubTransportDiagnosticEvents, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, ProtocolResourceError, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_frame_until,
};

use super::{
    artifact_authority::{
        InboundArtifactAuthority, OutboundArtifactAuthority, invalid_artifact_authority,
    },
    connection_pool::{CONNECTION_IDLE_TIMEOUT, ConnectionPool, DialClass, PooledRequest},
    friend_request::{FriendReceipt, PreparedFriendReceipt},
};
mod receipt_privacy;

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
const MAX_RECEIPT_FRAME_BYTES: u64 = FRAME_HEADER_LEN as u64 + RECEIPT_CARRIER_BODY_BYTES as u64;
const MAX_FRIEND_PACKET_REQUEST_BYTES: u64 = crate::resources::FRIEND_PACKET_REQUEST_BYTES as u64;
const MAX_FRIEND_PACKET_RESPONSE_BYTES: u64 =
    MAX_RECEIPT_FRAME_BYTES + ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT;
const MAX_FRIEND_PACKET_EXCHANGE_BYTES: u64 = ARTIFACT_AUTHORITY_SESSION_BYTES as u64;

/// A friend packet client. A-12: DMs to one peer device share one connection
/// while the conversation is active, each in its stream with its receipt;
/// the connection closes after a quiet period ([`ConnectionPool`]). Clients
/// handed the same pool share its connections.
#[derive(Clone, Debug)]
pub struct FriendPacketClient {
    dialer: HubDialer,
    deadline_policy: AuthorityExchangePolicy,
    connections: ConnectionPool,
    dial_class: DialClass,
}

impl FriendPacketClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket),
            deadline_policy: crate::resources::artifact_authority_exchange_policy(),
            connections: ConnectionPool::default(),
            dial_class: DialClass::Interactive,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            deadline_policy,
            ..Self::new()
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket)
                .with_connection_events(connection_events),
            ..Self::new()
        }
    }

    /// Sends over `connections`' connections instead of this client's own.
    #[must_use]
    pub fn with_connection_pool(mut self, connections: ConnectionPool) -> Self {
        self.connections = connections;
        self
    }

    /// Files this client's new dials under `class`: scheduled retries use the
    /// background lane so unreachable peers cannot starve a person's send.
    #[must_use]
    pub fn with_dial_class(mut self, class: DialClass) -> Self {
        self.dial_class = class;
        self
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendPacketBody,
        authority_plan: &ArtifactAuthorityPagePlan,
    ) -> Result<FriendReceipt, FriendPacketClientError> {
        // Test-only: the bot swarm's delayed and duplicated sends
        // (`swarm_hooks`); the receiver must keep one of each packet.
        #[cfg(feature = "swarm-hooks")]
        {
            crate::swarm_hooks::delay_send().await;
            let again = destination.clone();
            let result = self
                .send_once(endpoint, destination, body, authority_plan)
                .await;
            if result.is_ok() && crate::swarm_hooks::duplicate_this_send() {
                let _ = self.send_once(endpoint, again, body, authority_plan).await;
            }
            result
        }
        #[cfg(not(feature = "swarm-hooks"))]
        self.send_once(endpoint, destination, body, authority_plan)
            .await
    }

    async fn send_once(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendPacketBody,
        authority_plan: &ArtifactAuthorityPagePlan,
    ) -> Result<FriendReceipt, FriendPacketClientError> {
        let outbound = OutboundArtifactAuthority::new(&body.authority, authority_plan)?;
        let request_wire_bytes = encoded_packet_request_bytes(body, outbound.exact_framed_bytes())?;
        let destination_id = destination.id;
        let (connection, stream) = self.open_stream(endpoint, destination).await?;
        let mut authority_admission = connection.begin_authority_transfer();
        let result = match AuthorityExchangeDeadline::start(self.deadline_policy) {
            Ok(deadline) => {
                exchange_friend_packet(
                    stream,
                    body,
                    outbound,
                    request_wire_bytes,
                    deadline,
                    &mut authority_admission,
                )
                .await
            }
            Err(error) => Err(error.into()),
        };
        drop(authority_admission);
        if result.is_ok() {
            crate::connection_observer::tag_endpoint_purpose(
                destination_id,
                crate::connection_observer::ConnectionPurpose::friend(body.packet.to_account),
            );
        }
        // Every request on a pooled connection settles, so the pool can close it once idle.
        connection
            .finish(result.is_ok() || matches!(&result, Err(FriendPacketClientError::NoReceipt)));
        result
    }

    /// One bounded one-way notice on an already-live pooled connection.
    /// No dial, authority exchange, packet/receipt, or mailbox fallback occurs.
    pub async fn send_typing_on_live_connection(
        &self,
        endpoint: &IrohEndpoint,
        destination: crate::IrohEndpointId,
        device: &hub_crypto::DeviceKeyBundle,
        mut unsigned: hub_core::dm_typing::DmTypingUnsigned,
    ) -> Result<FriendTypingSendOutcome, FriendTypingSendError> {
        let Some(connection) =
            self.connections
                .checkout(endpoint.id(), destination, HubProtocol::FriendPacket)
        else {
            return Ok(FriendTypingSendOutcome::NoLiveConnection);
        };
        let result = timeout(Duration::from_secs(2), async {
            unsigned.sequence = connection
                .next_typing_sequence()
                .ok_or(FriendTypingSendError::SequenceExhausted)?;
            let secret = typing_exporter(&connection)?;
            let notice = secret
                .seal(device, unsigned)
                .map_err(|_| FriendTypingSendError::Binding)?;
            let mut stream = connection.open_bi().await?;
            crate::write_wire_body(stream.send_mut(), &notice, Duration::from_secs(2)).await?;
            stream.finish_request()?;
            stream.require_response_end(Duration::from_secs(2)).await?;
            Ok(FriendTypingSendOutcome::Written)
        })
        .await
        .map_err(|_| FriendTypingSendError::Timeout)
        .and_then(|r| r);
        // An optional notice's stream error is not a reason to evict a healthy
        // DM pool connection. A closed transport is removed by normal checkout.
        connection.finish(true);
        result
    }

    /// A user-initiated poke may open the authenticated friend channel over any
    /// permitted route. It has no durable delivery or mailbox path.
    pub async fn send_poke(
        &self,
        endpoint: &IrohEndpoint,
        destination: crate::IrohEndpointId,
        device: &hub_crypto::DeviceKeyBundle,
        mut unsigned: hub_core::dm_poke::DmPokeUnsigned,
    ) -> Result<FriendTypingSendOutcome, FriendTypingSendError> {
        let Ok((connection, mut stream)) = self
            .open_stream(endpoint, IrohEndpointAddr::new(destination))
            .await
        else {
            return Ok(FriendTypingSendOutcome::NoLiveConnection);
        };
        let result = timeout(Duration::from_secs(2), async {
            unsigned.sequence = connection
                .next_typing_sequence()
                .ok_or(FriendTypingSendError::SequenceExhausted)?;
            let secret = poke_exporter(&connection)?;
            let notice = secret
                .seal(device, unsigned)
                .map_err(|_| FriendTypingSendError::Binding)?;
            crate::write_wire_body(stream.send_mut(), &notice, Duration::from_secs(2)).await?;
            stream.finish_request()?;
            stream.require_response_end(Duration::from_secs(2)).await?;
            Ok(FriendTypingSendOutcome::Written)
        })
        .await
        .map_err(|_| FriendTypingSendError::Timeout)
        .and_then(|r| r);
        // A dropped poke is no reason to evict a healthy DM connection.
        connection.finish(true);
        result
    }

    /// Note 33, S7: one mini app realtime frame on an already-live pooled
    /// connection, as [`Self::send_typing_on_live_connection`] sends a typing
    /// notice: no dial, no packet, receipt or mailbox. The frame's sequence is
    /// the connection's typing sequence, so it rises across both kinds.
    pub async fn send_app_realtime_on_live_connection(
        &self,
        endpoint: &IrohEndpoint,
        destination: crate::IrohEndpointId,
        device: &hub_crypto::DeviceKeyBundle,
        mut unsigned: hub_core::webxdc_realtime::DmAppRealtimeUnsigned,
    ) -> Result<FriendTypingSendOutcome, FriendTypingSendError> {
        let Some(connection) =
            self.connections
                .checkout(endpoint.id(), destination, HubProtocol::FriendPacket)
        else {
            return Ok(FriendTypingSendOutcome::NoLiveConnection);
        };
        let result = timeout(Duration::from_secs(2), async {
            unsigned.sequence = connection
                .next_typing_sequence()
                .ok_or(FriendTypingSendError::SequenceExhausted)?;
            let secret = app_realtime_exporter(&connection)?;
            let frame = secret
                .seal(device, unsigned)
                .map_err(|_| FriendTypingSendError::Binding)?;
            let mut stream = connection.open_bi().await?;
            crate::write_wire_body(stream.send_mut(), &frame, Duration::from_secs(2)).await?;
            stream.finish_request()?;
            stream.require_response_end(Duration::from_secs(2)).await?;
            Ok(FriendTypingSendOutcome::Written)
        })
        .await
        .map_err(|_| FriendTypingSendError::Timeout)
        .and_then(|r| r);
        // A dropped realtime frame is no reason to evict a healthy connection.
        connection.finish(true);
        result
    }

    /// A stream to `destination` on the pooled connection, or on a new one
    /// when none is pooled or the pooled one no longer opens streams.
    async fn open_stream(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
    ) -> Result<(PooledRequest, HubBiStream), FriendPacketClientError> {
        let local = endpoint.id();
        // L3: the whole step -- a pooled stream, the dial slot, one dial and its first stream --
        // gets the dial's own deadline plus one accept allowance, so a queued or cold relayed
        // dial is not cancelled half way.
        let limits = self.dialer.limits();
        let step = crate::resources::dial_deadline(&limits) + limits.post_alpn_accept_timeout;
        timeout(step, async {
            if let Some(connection) =
                self.connections
                    .checkout(local, destination.id, HubProtocol::FriendPacket)
            {
                match connection.open_bi().await {
                    Ok(stream) => return Ok((connection, stream)),
                    Err(_) => connection.finish(false),
                }
            }
            let _dial = self
                .connections
                .dial_guard(
                    self.dial_class,
                    local,
                    destination.id,
                    HubProtocol::FriendPacket,
                )
                .await
                .map_err(HubConnectError::from)?;
            if let Some(connection) =
                self.connections
                    .checkout(local, destination.id, HubProtocol::FriendPacket)
            {
                match connection.open_bi().await {
                    Ok(stream) => return Ok((connection, stream)),
                    Err(_) => connection.finish(false),
                }
            }
            let connection = Arc::new(self.dialer.connect(endpoint, destination).await?);
            let connection = self
                .connections
                .insert(local, HubProtocol::FriendPacket, connection);
            let stream = connection.open_bi().await?;
            Ok((connection, stream))
        })
        .await
        .map_err(|_| FriendPacketClientError::Timeout)?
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
    mut outbound: OutboundArtifactAuthority<'_>,
    request_wire_bytes: u64,
    deadline: AuthorityExchangeDeadline,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<FriendReceipt, FriendPacketClientError> {
    let request_deadline =
        deadline.cumulative_deadline(request_wire_bytes, MAX_FRIEND_PACKET_EXCHANGE_BYTES)?;
    write_wire_value_until(&mut stream, body, deadline, request_deadline).await?;
    write_artifact_authority_pages_until(&mut stream, &mut outbound, deadline, request_deadline)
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
    .await
    .map_err(receipt_privacy::receipt_frame_error)?
    .decode()?;
    let receipt_frame_bytes = u64::try_from(response_budget.used_bytes())
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let response_authority_allowance = committed_authority_wire_allowance(&body.authority)?;
    let response_wire_allowance =
        checked_add_wire_bytes(receipt_frame_bytes, response_authority_allowance)?;
    if response_wire_allowance > MAX_FRIEND_PACKET_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    let total_wire_allowance = checked_add_wire_bytes(request_wire_bytes, response_wire_allowance)?;
    let response_deadline =
        deadline.cumulative_deadline(total_wire_allowance, MAX_FRIEND_PACKET_EXCHANGE_BYTES)?;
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
    .map_err(|_| FriendPacketClientError::Timeout)??;
    let authority = inbound.accept_eof_and_finalize()?;
    Ok(FriendReceipt { body, authority })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketClientError {
    /// A clean response EOF conveys no application persistence/read evidence.
    #[error("friend packet returned no application receipt")]
    NoReceipt,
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
    /// Rechecks current application signal consent immediately before a positive
    /// response starts. Services without a user preference retain enabled signals.
    fn allow_positive_receipt(&self) -> bool {
        true
    }
    /// Cheap per-peer admission for a live-only notice, checked before its body
    /// is decoded: the connection's peer budget and, for a poke, the receiver's
    /// opt-in. A refused notice is dropped without an event or any body work.
    fn admit_live_notice(&self, _peer: AuthenticatedTransportPeer, _kind: LiveNoticeKind) -> bool {
        true
    }
    /// Optional live-only one-way service. Never called for mailbox packets.
    fn handle_typing(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: hub_core::dm_typing::DmTypingNotice,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        async { Ok(()) }
    }
    /// Optional live-only one-way service. Never called for mailbox packets.
    fn handle_poke(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: hub_core::dm_poke::DmPokeNotice,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        async { Ok(()) }
    }
    /// Note 33, S7: one mini app realtime frame whose connection proof
    /// verified. Optional and live-only, like typing; never called for a
    /// mailbox packet.
    fn handle_app_realtime(
        &self,
        _peer: AuthenticatedTransportPeer,
        _frame: hub_core::webxdc_realtime::DmAppRealtimeFrame,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        async { Ok(()) }
    }
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> impl Future<Output = Result<PreparedFriendReceipt, FriendPacketServiceError>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveNoticeKind {
    Typing,
    Poke,
    AppRealtime,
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

impl<S: FriendPacketService> HubProtocolHandler for FriendPacketHandler<S> {
    /// Serves the connection's streams, one packet and its receipt each, up to
    /// its stream limit at once, until the client closes it or it carried no
    /// packet for [`CONNECTION_IDLE_TIMEOUT`]. The first packet must arrive
    /// within the handshake deadline. A failed exchange ends the connection;
    /// the client reconnects.
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let first = match timeout(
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
        let typing = TypingConnectionState::default();
        let mut exchanges = FuturesUnordered::new();
        exchanges.push(self.serve(&connection, peer, first, &typing));
        loop {
            let next = if exchanges.is_empty() {
                match timeout(CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                    Ok(next) => next,
                    Err(_) => {
                        connection.close(0u8.into(), b"friend packet idle");
                        return Ok(());
                    }
                }
            } else {
                tokio::select! {
                    next = connection.accept_bi() => next,
                    Some(served) = exchanges.next() => {
                        served?;
                        continue;
                    }
                }
            };
            match next {
                Ok(stream) => exchanges.push(self.serve(&connection, peer, stream, &typing)),
                // A stream past the limit was refused; the connection stays.
                Err(HubStreamError::Resource(_)) => {}
                Err(_) => return Ok(()),
            }
        }
    }
}

/// Ends only `stream`, whose packet this build does not know, with
/// [`crate::PEER_UNSUPPORTED_CODE`]: the newer sender learns it is unsupported here, and the
/// connection and its other packets go on.
fn reset_unsupported(stream: &mut HubBiStream) {
    let code = iroh::endpoint::VarInt::from_u32(crate::PEER_UNSUPPORTED_CODE);
    let _ = stream.send_mut().reset(code);
    let _ = stream.recv_mut().stop(code);
}

impl<S: FriendPacketService> FriendPacketHandler<S> {
    /// Answers the one packet `stream` carries with its receipt.
    async fn serve(
        &self,
        connection: &HubConnection,
        peer: AuthenticatedTransportPeer,
        mut stream: HubBiStream,
        typing: &TypingConnectionState,
    ) -> Result<(), AcceptError> {
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?
            // 0.0.3 review A5: a stream that sends nothing holds a stranger's place for one
            // frame's read time, not the whole 60 s service allowance.
            .min(
                tokio::time::Instant::now()
                    + ProtocolLimits::for_protocol(HubProtocol::FriendPacket).frame_read_timeout,
            );
        let mut request_budget =
            AuthorityExchangeFrameBudget::new(crate::resources::FRIEND_PACKET_REQUEST_BYTES);
        let frame = match read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[
                MessageType::Packet,
                MessageType::DmTyping,
                MessageType::DmAppRealtime,
                MessageType::DmPoke,
            ],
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
                    HubProtocol::FriendPacket,
                    &error,
                    0,
                ));
                if error.is_unknown_to_this_build() {
                    reset_unsupported(&mut stream);
                    return Ok(());
                }
                return Err(AcceptError::from_err(error));
            }
        };
        if frame.header().message_type() == MessageType::DmTyping {
            stream
                .require_request_end(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err)?;
            if typing.ready.load(std::sync::atomic::Ordering::Acquire)
                && self.service.admit_live_notice(peer, LiveNoticeKind::Typing)
                && let Ok(notice) = frame.decode::<hub_core::dm_typing::DmTypingNotice>()
                && let Ok(secret) = typing_exporter(connection)
                && secret.verify(&notice).is_ok()
                && typing.last.fetch_max(
                    notice.unsigned.sequence,
                    std::sync::atomic::Ordering::AcqRel,
                ) < notice.unsigned.sequence
                && typing.admit_notice(notice.unsigned.active)
            {
                // Ignore a refused optional notice; no durable receipt is manufactured.
                let _ = timeout(
                    Duration::from_secs(2),
                    self.service.handle_typing(peer, notice),
                )
                .await;
            }
            return stream
                .finish_response(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err);
        }
        if frame.header().message_type() == MessageType::DmPoke {
            stream
                .require_request_end(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err)?;
            // The receiver's opt-out and the peer's notice budget are checked before the body is
            // decoded. A refused poke is dropped without a receipt; the log names the gate.
            let dropped = if !typing.ready.load(std::sync::atomic::Ordering::Acquire) {
                Some("connection_not_ready")
            } else if !self.service.admit_live_notice(peer, LiveNoticeKind::Poke) {
                Some("not_admitted")
            } else {
                match frame.decode::<hub_core::dm_poke::DmPokeNotice>() {
                    Err(_) => Some("undecodable"),
                    Ok(notice) => match poke_exporter(connection) {
                        Err(_) => Some("no_exporter"),
                        Ok(secret) if secret.verify(&notice).is_err() => Some("unverified"),
                        Ok(_)
                            if typing.last.fetch_max(
                                notice.unsigned.sequence,
                                std::sync::atomic::Ordering::AcqRel,
                            ) >= notice.unsigned.sequence =>
                        {
                            Some("replayed_sequence")
                        }
                        Ok(_) => {
                            match timeout(
                                Duration::from_secs(2),
                                self.service.handle_poke(peer, notice),
                            )
                            .await
                            {
                                Ok(Ok(())) => None,
                                Ok(Err(_)) => Some("refused"),
                                Err(_) => Some("timed_out"),
                            }
                        }
                    },
                }
            };
            if let Some(gate) = dropped {
                tracing::debug!(peer = ?peer.endpoint_id(), gate, "friend packet: a poke was dropped");
            }
            return stream
                .finish_response(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err);
        }
        if frame.header().message_type() == MessageType::DmAppRealtime {
            stream
                .require_request_end(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err)?;
            if typing.ready.load(std::sync::atomic::Ordering::Acquire)
                && self
                    .service
                    .admit_live_notice(peer, LiveNoticeKind::AppRealtime)
                && let Ok(realtime) =
                    frame.decode::<hub_core::webxdc_realtime::DmAppRealtimeFrame>()
                && let Ok(secret) = app_realtime_exporter(connection)
                && secret.verify(&realtime).is_ok()
                && typing.realtime_last.fetch_max(
                    realtime.unsigned.sequence,
                    std::sync::atomic::Ordering::AcqRel,
                ) < realtime.unsigned.sequence
                && typing.admit_realtime(realtime.unsigned.payload.as_slice().len())
            {
                // A refused or slow frame is dropped; nothing is queued or stored.
                let _ = timeout(
                    Duration::from_secs(2),
                    self.service.handle_app_realtime(peer, realtime),
                )
                .await;
            }
            return stream
                .finish_response(Duration::from_secs(2))
                .await
                .map_err(AcceptError::from_err);
        }
        let byte_count = u64::try_from(frame.body().len()).unwrap_or(u64::MAX);
        let body: FriendPacketBody = match frame.decode() {
            Ok(body) => body,
            Err(error) => {
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendPacket,
                    &error,
                    byte_count,
                ));
                if error.is_unknown_to_this_build() {
                    reset_unsupported(&mut stream);
                    return Ok(());
                }
                return Err(AcceptError::from_err(error));
            }
        };
        let request_authority_allowance =
            committed_authority_wire_allowance(&body.authority).map_err(AcceptError::from_err)?;
        let request_wire_allowance = checked_add_wire_bytes(
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?,
            request_authority_allowance,
        )
        .map_err(AcceptError::from_err)?;
        let request_deadline = deadline
            .cumulative_deadline(request_wire_allowance, MAX_FRIEND_PACKET_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let mut authority_admission = connection.begin_authority_transfer();
        let inbound = timeout_at(
            request_deadline,
            read_request_artifact_authority_pages(
                &mut stream,
                &body.authority,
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
        let authority = inbound
            .accept_eof_and_finalize()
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
                self.service.handle(peer, body, authority),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
        .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?;
        let receipt = match receipt {
            Ok(receipt)
                if receipt.body.receipt.unsigned.status == ReceiptStatus::RECEIVED
                    && !self.service.allow_positive_receipt() =>
            {
                Err(FriendPacketServiceError::ReceiptSuppressed)
            }
            result => result,
        };
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(FriendPacketServiceError::ReceiptSuppressed) => {
                let remaining = service_deadline.saturating_duration_since(Instant::now());
                let result = timeout_at(service_deadline, stream.finish_response(remaining))
                    .await
                    .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
                    .map_err(AcceptError::from_err);
                if result.is_ok() {
                    typing
                        .ready
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                return result;
            }
            Err(error) => return Err(AcceptError::from_err(error)),
        };
        let mut outbound =
            OutboundArtifactAuthority::new(&receipt.body.authority, &receipt.authority_plan)
                .map_err(AcceptError::from_err)?;
        let response_wire_bytes =
            encoded_receipt_response_bytes(&receipt.body, outbound.exact_framed_bytes())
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
        write_artifact_authority_pages_until(
            &mut stream,
            &mut outbound,
            deadline,
            response_deadline,
        )
        .await
        .map_err(AcceptError::from_err)?;
        let finish_timeout = response_deadline.saturating_duration_since(Instant::now());
        let result = timeout_at(response_deadline, stream.finish_response(finish_timeout))
            .await
            .map_err(|_| AcceptError::from_err(FriendPacketServiceError::Timeout))?
            .map_err(AcceptError::from_err);
        if result.is_ok() {
            typing
                .ready
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketServiceError {
    /// The application admitted the packet and suppresses its positive signal.
    #[error("friend packet application receipt is suppressed")]
    ReceiptSuppressed,
    #[error("friend packet application rejected the packet: {0}")]
    Rejected(&'static str),
    #[error("friend packet exchange deadline elapsed")]
    Timeout,
}

fn encoded_packet_request_bytes(
    body: &FriendPacketBody,
    authority_bytes: u64,
) -> Result<u64, FrameIoError> {
    validate_outbound_authority_bytes(authority_bytes)?;
    let body_bytes = encoded_wire_frame_bytes(body)?;
    let total = checked_add_wire_bytes(body_bytes, authority_bytes)?;
    if total > MAX_FRIEND_PACKET_REQUEST_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn encoded_receipt_response_bytes(
    body: &ReceiptBody,
    authority_bytes: u64,
) -> Result<u64, FrameIoError> {
    validate_outbound_authority_bytes(authority_bytes)?;
    let body_bytes = encoded_wire_frame_bytes(body)?;
    let total = checked_add_wire_bytes(body_bytes, authority_bytes)?;
    if total > MAX_FRIEND_PACKET_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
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
    authority: &ArtifactAuthorityCarrier,
) -> Result<u64, FrameIoError> {
    authority
        .validate_shape()
        .map_err(|_| invalid_artifact_authority())?;
    let allowance = proofless_artifact_authority_page_wire_allowance(authority)
        .map_err(|_| invalid_artifact_authority())?;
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
            MAX_FRIEND_PACKET_RESPONSE_BYTES,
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
            MAX_FRIEND_PACKET_REQUEST_BYTES,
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

#[cfg(test)]
mod outbound_authority_byte_tests {
    use hub_core::{
        bounded::BoundedVec,
        governance::GovernanceRefs,
        ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, PacketId},
        manifest_authority::ManifestAuthorityCommitment,
        sender_authority::{
            ArtifactAuthorityCarrier, ArtifactAuthorityEvidence, ArtifactSubject,
            CurrentCarriageProof, CurrentCarriageProofUnsigned, CurrentCarriageSlot,
            proofless_artifact_authority_page_wire_allowance,
        },
        wire::{Ed25519Signature, WireVersion},
    };

    use super::{ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT, validate_outbound_authority_bytes};

    fn commitment(manifest: u8) -> ManifestAuthorityCommitment {
        ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            target_manifest_id: ManifestId::from_bytes([manifest; 32]),
            target_manifest_generation: 100_000,
            target_governance_heads: GovernanceRefs::new(
                (1..=hub_core::limits::GOVERNANCE_HEADS_PARENTS)
                    .map(|index| GovernanceOpId::from_bytes([index as u8; 32]))
                    .collect(),
            )
            .unwrap(),
            evidence_set_hash: hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([5; 32]),
            operation_count: 100_000,
            aggregate_closure_byte_count: 64 * 1024 * 1024,
        }
    }

    #[test]
    fn outbound_authority_bytes_have_no_body_slack() {
        assert!(validate_outbound_authority_bytes(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT).is_ok());
        assert!(
            validate_outbound_authority_bytes(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT + 1).is_err()
        );
    }

    #[test]
    fn maximum_artifact_carrier_allowance_fits_artifact_direction_limit() {
        let historical = commitment(2);
        let current = commitment(3);
        let subject = ArtifactSubject::packet(PacketId::from_bytes([6; 32]));
        let carrier = ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject,
            historical_evidence_ref: 0,
            current: Some(CurrentCarriageSlot {
                version: WireVersion::new(),
                proof: CurrentCarriageProof {
                    version: WireVersion::new(),
                    unsigned: CurrentCarriageProofUnsigned {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        subject,
                        signer_device_id: DeviceId::from_bytes([7; 32]),
                        signer_device_generation: 1,
                        current_authority: current.clone(),
                    },
                    device_signature: Ed25519Signature::from_bytes([8; 64]),
                },
                evidence_ref: 1,
            }),
            evidence: BoundedVec::new(vec![
                ArtifactAuthorityEvidence {
                    version: WireVersion::new(),
                    commitment: historical,
                    inline_manifest_proof: None,
                },
                ArtifactAuthorityEvidence {
                    version: WireVersion::new(),
                    commitment: current,
                    inline_manifest_proof: None,
                },
            ])
            .unwrap(),
        };
        let allowance = proofless_artifact_authority_page_wire_allowance(&carrier).unwrap();

        assert!(allowance > crate::AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT);
        assert!(allowance <= ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT);
        let packet =
            (hub_core::limits::PACKET_BODY_BYTES + hub_core::frame::FRAME_HEADER_LEN) as u64;
        assert!(packet + allowance <= super::MAX_FRIEND_PACKET_REQUEST_BYTES);
    }
}

/// The live-only notices of one inbound connection: typing and (note 33, S7)
/// mini app realtime frames. Both wait for a first full packet exchange.
struct TypingConnectionState {
    ready: std::sync::atomic::AtomicBool,
    last: std::sync::atomic::AtomicU64,
    gate: std::sync::Mutex<Option<(Instant, bool)>>,
    /// The newest realtime frame sequence taken on this connection.
    realtime_last: std::sync::atomic::AtomicU64,
    /// The connection's realtime byte bucket, judged before any App work, so
    /// a flooding peer costs no authority checks.
    realtime: std::sync::Mutex<hub_core::webxdc_realtime::RealtimeBucket>,
    opened: Instant,
}
impl Default for TypingConnectionState {
    fn default() -> Self {
        Self {
            ready: std::sync::atomic::AtomicBool::new(false),
            last: std::sync::atomic::AtomicU64::new(0),
            gate: std::sync::Mutex::new(None),
            realtime_last: std::sync::atomic::AtomicU64::new(0),
            realtime: std::sync::Mutex::new(hub_core::webxdc_realtime::RealtimeBucket::new(0)),
            opened: Instant::now(),
        }
    }
}
impl TypingConnectionState {
    /// Whether one realtime frame of `bytes` payload bytes fits the
    /// connection's bucket; one that does not is dropped, never queued.
    fn admit_realtime(&self, bytes: usize) -> bool {
        let now_ms = u64::try_from(
            Instant::now()
                .saturating_duration_since(self.opened)
                .as_millis(),
        )
        .unwrap_or(u64::MAX);
        let mut bucket = self
            .realtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bucket.admit(bytes, now_ms) == hub_core::webxdc_realtime::RealtimeVerdict::Pass
    }

    fn admit_notice(&self, active: bool) -> bool {
        let mut gate = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        match *gate {
            Some((last, true)) if !active => {
                *gate = Some((last, false));
                true
            }
            Some((last, _)) if now.saturating_duration_since(last) < Duration::from_secs(3) => {
                false
            }
            _ if active => {
                *gate = Some((now, true));
                true
            }
            _ => false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendTypingSendOutcome {
    NoLiveConnection,
    Written,
}
#[derive(Debug, thiserror::Error)]
pub enum FriendTypingSendError {
    #[error("typing sequence exhausted")]
    SequenceExhausted,
    #[error("typing connection binding unavailable")]
    Binding,
    #[error("live typing deadline elapsed")]
    Timeout,
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
}
/// Note 33, S7: the connection's realtime exporter secret.
fn app_realtime_exporter(
    connection: &HubConnection,
) -> Result<hub_crypto::webxdc_realtime::DmAppRealtimeExporterSecret, FriendTypingSendError> {
    let mut secret = zeroize::Zeroizing::new([0; 32]);
    connection
        .export_keying_material(
            &mut secret[..],
            hub_core::webxdc_realtime::DM_APP_REALTIME_EXPORTER_LABEL,
            b"friend-packet-live-only",
        )
        .map_err(|_| FriendTypingSendError::Binding)?;
    hub_crypto::webxdc_realtime::DmAppRealtimeExporterSecret::from_bytes(secret)
        .map_err(|_| FriendTypingSendError::Binding)
}
fn poke_exporter(
    connection: &HubConnection,
) -> Result<hub_crypto::dm_poke::DmPokeExporterSecret, FriendTypingSendError> {
    let mut secret = zeroize::Zeroizing::new([0; 32]);
    connection
        .export_keying_material(
            &mut secret[..],
            hub_core::dm_poke::DM_POKE_EXPORTER_LABEL,
            b"friend-packet-live-only",
        )
        .map_err(|_| FriendTypingSendError::Binding)?;
    hub_crypto::dm_poke::DmPokeExporterSecret::from_bytes(secret)
        .map_err(|_| FriendTypingSendError::Binding)
}

fn typing_exporter(
    connection: &HubConnection,
) -> Result<hub_crypto::dm_typing::DmTypingExporterSecret, FriendTypingSendError> {
    let mut secret = zeroize::Zeroizing::new([0; 32]);
    connection
        .export_keying_material(
            &mut secret[..],
            hub_core::dm_typing::DM_TYPING_EXPORTER_LABEL,
            b"friend-packet-live-only",
        )
        .map_err(|_| FriendTypingSendError::Binding)?;
    hub_crypto::dm_typing::DmTypingExporterSecret::from_bytes(secret)
        .map_err(|_| FriendTypingSendError::Binding)
}
