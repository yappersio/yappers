//! Exact live R staging followed by empty clean EOF (I15/I21, coordinator item 9).
//! No PacketId, receipt, custody or contact state is created by this transport.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use std::ops::{Deref, DerefMut};

/// A response direction whose ordinary Drop may implicitly finish rather than reset.
pub(super) trait AbortResponse {
    /// Prevents a failed stage from appearing to finish cleanly.
    fn abort_response(&mut self);
}
impl AbortResponse for crate::HubBiStream {
    fn abort_response(&mut self) {
        let _ = self.send_mut().reset(0u8.into());
    }
}

/// Resets on any failed/cancelled service path; clean completion is explicit.
pub(super) struct ResponseGuard<T: AbortResponse = crate::HubBiStream> {
    stream: T,
    complete: bool,
}
impl<T: AbortResponse> ResponseGuard<T> {
    /// Arms reset-on-drop before reading any request bytes.
    pub(super) fn new(stream: T) -> Self {
        Self {
            stream,
            complete: false,
        }
    }
    /// Called only after successful durable-stage/response finish.
    pub(super) fn complete(&mut self) {
        self.complete = true;
    }
}
impl<T: AbortResponse> Deref for ResponseGuard<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.stream
    }
}
impl<T: AbortResponse> DerefMut for ResponseGuard<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.stream
    }
}
impl<T: AbortResponse> Drop for ResponseGuard<T> {
    fn drop(&mut self) {
        if !self.complete {
            self.stream.abort_response();
        }
    }
}

#[cfg(test)]
mod tests;

impl FriendRequestClient {
    /// Sends exactly FriendRequestBody, half-closes, and requires an empty clean response.
    /// Ok means transport completion only: no UI/custody/consent state may derive
    /// from it, and the existing mailbox request remains until decision/expiry.
    pub async fn send_request(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendRequestBody,
    ) -> Result<(), FriendRequestClientError> {
        let request_bytes = encoded_wire_frame_bytes(body)?;
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(FrameIoError::from)?;
        let until = (Instant::now() + self.dialer.limits().post_alpn_accept_timeout)
            .min(deadline.hard_deadline());
        let (connection, mut stream) = timeout_at(until, async {
            let connection = self.dialer.connect(endpoint, destination).await?;
            let stream = connection.open_bi().await?;
            Ok::<_, FriendRequestClientError>((connection, stream))
        })
        .await
        .map_err(|_| FriendRequestClientError::Timeout)??;
        let result = async {
            let until = deadline
                .cumulative_deadline(request_bytes, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
                .map_err(FrameIoError::from)?;
            write_wire_value_until(&mut stream, body, deadline, until).await?;
            stream.finish_request()?;
            timeout_at(until, stream.require_response_end(FINISH_TIMEOUT))
                .await
                .map_err(|_| FriendRequestClientError::Timeout)??;
            Ok(())
        }
        .await;
        connection.close(0u8.into(), b"live request transport complete");
        result
    }
}

pub(super) async fn receive<S: FriendRequestService>(
    handler: &FriendRequestHandler<S>,
    peer: AuthenticatedTransportPeer,
    stream: &mut crate::HubBiStream,
    body: FriendRequestBody,
    deadline: AuthorityExchangeDeadline,
    wire_bytes: usize,
) -> Result<(), AcceptError> {
    let wire_bytes = u64::try_from(wire_bytes).map_err(AcceptError::from_err)?;
    let until = deadline
        .cumulative_deadline(wire_bytes, MAX_FRIEND_REQUEST_EXCHANGE_BYTES)
        .map_err(AcceptError::from_err)?;
    timeout_at(until, stream.require_request_end(FINISH_TIMEOUT))
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(AcceptError::from_err)?;
    timeout_at(
        until,
        timeout(
            handler.deadline_policy.service_allowance(),
            handler.service.stage_request(peer, body),
        ),
    )
    .await
    .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
    .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
    .map_err(AcceptError::from_err)?;
    timeout_at(
        until,
        stream.finish_response(until.saturating_duration_since(Instant::now())),
    )
    .await
    .map_err(|_| AcceptError::from_err(FrameIoError::WriteTimeout))?
    .map_err(AcceptError::from_err)
}
