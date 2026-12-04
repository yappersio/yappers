//! `/hub/link-preview/1`: one url asked of a mailbox host's link preview service, and its
//! answer (`hub_core::link_preview`). The transport authenticates the requester's endpoint,
//! which the service keys its rate limit by; the request names nothing else about it. Only a
//! hosted mailbox serves the protocol; a device router never does.
use std::{future::Future, time::Duration};

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubDialer, HubProtocol, HubProtocolHandler,
    IrohEndpoint, IrohEndpointAddr, ProtocolAcceptError, read_frame, write_wire_body,
};
use hub_core::{
    link_preview::{LinkPreviewOutcome, LinkPreviewRequest, LinkPreviewResponse},
    message::MessageType,
};

/// How long a preview may take, past the service's own deadline; past it the service answers
/// unavailable, and the requester gives up.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(15);
/// How long ending a stream may take on either side.
const STREAM_END_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the answer to one request.
pub trait LinkPreviewProvider: Send + Sync + std::fmt::Debug + 'static {
    fn preview(
        &self,
        peer: AuthenticatedTransportPeer,
        request: LinkPreviewRequest,
    ) -> impl Future<Output = LinkPreviewResponse> + Send;
}

#[derive(Debug, thiserror::Error)]
#[error("the link preview request did not arrive in time")]
struct RequestTimedOut;

/// Serves one request on one stream per connection.
#[derive(Debug)]
pub struct LinkPreviewHandler<P> {
    provider: P,
    limits: crate::ProtocolLimits,
}

impl<P> LinkPreviewHandler<P> {
    #[must_use]
    pub fn new(provider: P) -> Self {
        Self {
            provider,
            limits: crate::ProtocolLimits::link_preview_service(),
        }
    }
}

impl<P: LinkPreviewProvider> HubProtocolHandler for LinkPreviewHandler<P> {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream =
            tokio::time::timeout(self.limits.frame_read_timeout, connection.accept_bi())
                .await
                .map_err(|_| ProtocolAcceptError::from_err(RequestTimedOut))?
                .map_err(|error| ProtocolAcceptError::from_err(error))?;
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::LinkPreviewRequest],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(|error| ProtocolAcceptError::from_err(error))?;
        stream
            .require_request_end(STREAM_END_TIMEOUT)
            .await
            .map_err(|error| ProtocolAcceptError::from_err(error))?;
        let request = frame
            .decode::<LinkPreviewRequest>()
            .map_err(|error| ProtocolAcceptError::from_err(error))?;
        let request_id = request.request_id;
        // A preview past the deadline is answered unavailable rather than left without one.
        let response = tokio::time::timeout(PREVIEW_TIMEOUT, self.provider.preview(peer, request))
            .await
            .unwrap_or_else(|_| {
                LinkPreviewResponse::without_preview(request_id, LinkPreviewOutcome::UNAVAILABLE)
            });
        write_wire_body(
            stream.send_mut(),
            &response,
            self.limits.frame_write_timeout,
        )
        .await
        .map_err(|error| ProtocolAcceptError::from_err(error))?;
        stream
            .finish_response(STREAM_END_TIMEOUT)
            .await
            .map_err(|error| ProtocolAcceptError::from_err(error))?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LinkPreviewClientError {
    #[error(transparent)]
    Connect(#[from] crate::HubConnectError),
    #[error(transparent)]
    Stream(#[from] crate::HubStreamError),
    #[error(transparent)]
    Frame(#[from] crate::FrameIoError),
    #[error("the link preview service did not answer in time")]
    Timeout,
    #[error("the link preview service answered another request")]
    WrongRequest,
}

/// Asks the link preview service at `peer` for one preview. The connection is closed once the
/// answer is in.
pub async fn fetch_link_preview(
    endpoint: &IrohEndpoint,
    peer: IrohEndpointAddr,
    request: LinkPreviewRequest,
) -> Result<LinkPreviewResponse, LinkPreviewClientError> {
    let expected = request.request_id;
    tokio::time::timeout(PREVIEW_TIMEOUT, async {
        let connection = HubDialer::new(HubProtocol::LinkPreview)
            .connect(endpoint, peer)
            .await?;
        let mut stream = connection.open_bi().await?;
        write_wire_body(stream.send_mut(), &request, PREVIEW_TIMEOUT).await?;
        stream.finish_request()?;
        let response =
            crate::read_wire_body::<LinkPreviewResponse>(stream.recv_mut(), PREVIEW_TIMEOUT)
                .await?;
        let response = answer_to(expected, response)?;
        stream.require_response_end(STREAM_END_TIMEOUT).await?;
        connection.close(0u8.into(), b"link preview done");
        Ok(response)
    })
    .await
    .map_err(|_| LinkPreviewClientError::Timeout)?
}

/// `response` when it answers the request `expected` names.
fn answer_to(
    expected: [u8; 16],
    response: LinkPreviewResponse,
) -> Result<LinkPreviewResponse, LinkPreviewClientError> {
    if response.request_id == expected {
        Ok(response)
    } else {
        Err(LinkPreviewClientError::WrongRequest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answer_to_the_request_sent_is_taken() {
        let answer = LinkPreviewResponse::without_preview([1; 16], LinkPreviewOutcome::BUSY);
        assert_eq!(answer_to([1; 16], answer.clone()).unwrap(), answer);
        assert!(matches!(
            answer_to([2; 16], answer),
            Err(LinkPreviewClientError::WrongRequest)
        ));
    }
}
