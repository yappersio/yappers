use std::{future::Future, time::Duration};

use hub_core::{
    friend::{FriendPacketBody, ReceiptBody},
    message::MessageTypeV2,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubConnectionEvents,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame_v2, write_v2_frame,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct FriendPacketClient {
    dialer: HubDialer,
}

impl FriendPacketClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendPacket)
                .with_connection_events(connection_events),
        }
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendPacketBody,
    ) -> Result<ReceiptBody, FriendPacketClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_friend_packet(&connection, body, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(FriendPacketClientError::Timeout),
        };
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
    connection: &HubConnection,
    body: &FriendPacketBody,
    limits: ProtocolLimits,
) -> Result<ReceiptBody, FriendPacketClientError> {
    let mut stream = connection.open_bi().await?;
    write_v2_frame(stream.send_mut(), body, limits.frame_write_timeout).await?;
    let receipt = read_frame_v2(
        stream.recv_mut(),
        &[MessageTypeV2::Receipt],
        limits.frame_read_timeout,
    )
    .await?
    .decode()?;
    stream.finish_session(FINISH_TIMEOUT).await?;
    Ok(receipt)
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error("friend packet exchange deadline elapsed")]
    Timeout,
}

pub trait FriendPacketService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> impl Future<Output = Result<ReceiptBody, FriendPacketServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendPacketHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> FriendPacketHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendPacket),
        }
    }
}

impl<S: FriendPacketService> HubProtocolHandler for FriendPacketHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let frame = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::Packet],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?;
        let body = frame.decode().map_err(AcceptError::from_err)?;
        let receipt = self
            .service
            .handle(peer, body)
            .await
            .map_err(AcceptError::from_err)?;
        write_v2_frame(stream.send_mut(), &receipt, self.limits.frame_write_timeout)
            .await
            .map_err(AcceptError::from_err)?;
        stream
            .finish_session(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketServiceError {
    #[error("friend packet application rejected the packet: {0}")]
    Rejected(&'static str),
}
