use std::{future::Future, time::Duration};

use hub_core::{
    friend::{FriendDecisionBody, FriendRequestBody, ReceiptBody},
    message::MessageType,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubConnectionEvents,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, HubTransportDiagnosticEvent,
    HubTransportDiagnosticEvents, IrohEndpoint, IrohEndpointAddr, ProtocolLimits, read_frame,
    write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FriendControlBody {
    Request(FriendRequestBody),
    Decision(FriendDecisionBody),
}

#[derive(Clone, Debug)]
pub struct FriendRequestClient {
    dialer: HubDialer,
}

impl FriendRequestClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest)
                .with_connection_events(connection_events),
        }
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendControlBody,
    ) -> Result<ReceiptBody, FriendRequestClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_friend_control(&connection, body, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(FriendRequestClientError::Timeout),
        };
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
    connection: &HubConnection,
    body: &FriendControlBody,
    limits: ProtocolLimits,
) -> Result<ReceiptBody, FriendRequestClientError> {
    let mut stream = connection.open_bi().await?;
    match body {
        FriendControlBody::Request(body) => {
            write_wire_body(stream.send_mut(), body, limits.frame_write_timeout).await?;
        }
        FriendControlBody::Decision(body) => {
            write_wire_body(stream.send_mut(), body, limits.frame_write_timeout).await?;
        }
    }
    stream.finish_request()?;
    let receipt = read_frame(
        stream.recv_mut(),
        &[MessageType::Receipt],
        limits.frame_read_timeout,
    )
    .await?
    .decode()?;
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(receipt)
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestClientError {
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
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
    ) -> impl Future<Output = Result<ReceiptBody, FriendRequestServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendRequestHandler<S> {
    service: S,
    limits: ProtocolLimits,
    diagnostics: Option<HubTransportDiagnosticEvents>,
}

impl<S> FriendRequestHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendRequest),
            diagnostics: None,
        }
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
        let mut stream = match tokio::time::timeout(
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
        let frame = match read_frame(
            stream.recv_mut(),
            &[MessageType::FriendRequest, MessageType::FriendDecision],
            self.limits.frame_read_timeout,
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
                Ok(body) => FriendControlBody::Decision(body),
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
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        let receipt = self
            .service
            .handle(peer, body)
            .await
            .map_err(AcceptError::from_err)?;
        write_wire_body(stream.send_mut(), &receipt, self.limits.frame_write_timeout)
            .await
            .map_err(AcceptError::from_err)?;
        stream
            .finish_response(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestServiceError {
    #[error("friend request handler received an invalid message type")]
    WrongMessage,
    #[error("friend request application rejected the request: {0}")]
    Rejected(&'static str),
}
