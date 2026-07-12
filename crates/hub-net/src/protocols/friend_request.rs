use std::{future::Future, time::Duration};

use hub_core::{
    friend_v2::{FriendDecisionBodyV2, FriendRequestBodyV2, ReceiptBodyV2},
    message::MessageTypeV2,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubProtocolHandler, ProtocolLimits, read_frame_v2,
    write_v2_frame,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FriendControlBodyV2 {
    Request(FriendRequestBodyV2),
    Decision(FriendDecisionBodyV2),
}

pub trait FriendRequestServiceV2: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBodyV2,
    ) -> impl Future<Output = Result<ReceiptBodyV2, FriendRequestServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendRequestHandlerV2<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> FriendRequestHandlerV2<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendRequestV2),
        }
    }
}

impl<S: FriendRequestServiceV2> HubProtocolHandler for FriendRequestHandlerV2<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let frame = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::FriendRequest, MessageTypeV2::FriendDecision],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?;
        let body = match frame.header().message_type() {
            MessageTypeV2::FriendRequest => {
                FriendControlBodyV2::Request(frame.decode().map_err(AcceptError::from_err)?)
            }
            MessageTypeV2::FriendDecision => {
                FriendControlBodyV2::Decision(frame.decode().map_err(AcceptError::from_err)?)
            }
            _ => {
                return Err(AcceptError::from_err(
                    FriendRequestServiceError::WrongMessage,
                ));
            }
        };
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
pub enum FriendRequestServiceError {
    #[error("friend request handler received an invalid message type")]
    WrongMessage,
    #[error("friend request application rejected the request: {0}")]
    Rejected(&'static str),
}
