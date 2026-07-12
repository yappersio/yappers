use std::{future::Future, time::Duration};

use hub_core::{
    friend_v2::{FriendPacketBodyV2, ReceiptBodyV2},
    message::MessageTypeV2,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubProtocolHandler, ProtocolLimits, read_frame_v2,
    write_v2_frame,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

pub trait FriendPacketServiceV2: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBodyV2,
    ) -> impl Future<Output = Result<ReceiptBodyV2, FriendPacketServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendPacketHandlerV2<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> FriendPacketHandlerV2<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendPacketV2),
        }
    }
}

impl<S: FriendPacketServiceV2> HubProtocolHandler for FriendPacketHandlerV2<S> {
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
