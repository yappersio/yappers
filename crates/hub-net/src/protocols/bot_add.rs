//! `/hub/bot-add/1`: one read-only card request or one signed add request
//! to a bot's endpoint, and its answer. The transport already authenticates
//! the endpoint; the add request's device signature is verified by the bot
//! against its own synced room copy after it joins.
use std::{future::Future, time::Duration};

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubDialer, HubProtocol, HubProtocolHandler,
    IrohEndpoint, IrohEndpointAddr, ProtocolAcceptError, read_frame, write_wire_body,
};
use hub_core::{
    bot_add::{BotAddPreviewRequest, BotAddPreviewResponse, BotAddRequest, BotAddResponse},
    message::MessageType,
};

/// A preview is read-only and quick.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(20);
/// An add request may wait for the bot to join and sync enough of the room to
/// verify the requester's right.
const ADD_TIMEOUT: Duration = Duration::from_secs(120);

pub trait BotAddService: Send + Sync + std::fmt::Debug + 'static {
    fn preview(
        &self,
        peer: AuthenticatedTransportPeer,
        request: BotAddPreviewRequest,
    ) -> impl Future<Output = Result<BotAddPreviewResponse, BotAddServiceError>> + Send;

    /// `source` is the direct address the request came from, `None` when
    /// it was relayed: the bot keeps a window per transport source.
    fn add(
        &self,
        peer: AuthenticatedTransportPeer,
        source: Option<std::net::IpAddr>,
        request: BotAddRequest,
    ) -> impl Future<Output = Result<BotAddResponse, BotAddServiceError>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotAddServiceError {
    #[error("this account answers no bot add requests")]
    Unavailable,
    #[error("the question was refused")]
    Refused,
}

#[derive(Debug)]
pub struct BotAddHandler<S> {
    service: S,
    limits: crate::ProtocolLimits,
}

impl<S> BotAddHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: crate::ProtocolLimits::for_protocol(HubProtocol::BotAdd),
        }
    }
}

impl<S: BotAddService> HubProtocolHandler for BotAddHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let source = connection.selected_transport().direct_ip;
        let mut stream =
            tokio::time::timeout(self.limits.frame_read_timeout, connection.accept_bi())
                .await
                .map_err(|_| ProtocolAcceptError::from_err(BotAddServiceError::Unavailable))?
                .map_err(|error| ProtocolAcceptError::from_err(error))?;
        let frame = read_frame(
            stream.recv_mut(),
            &[
                MessageType::BotAddPreviewRequest,
                MessageType::BotAddRequest,
            ],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(|error| ProtocolAcceptError::from_err(error))?;
        stream
            .require_request_end(Duration::from_secs(10))
            .await
            .map_err(|error| ProtocolAcceptError::from_err(error))?;
        match frame.header().message_type() {
            MessageType::BotAddPreviewRequest => {
                let request = frame
                    .decode::<BotAddPreviewRequest>()
                    .map_err(|error| ProtocolAcceptError::from_err(error))?;
                let response =
                    tokio::time::timeout(PREVIEW_TIMEOUT, self.service.preview(peer, request))
                        .await
                        .map_err(|_| {
                            ProtocolAcceptError::from_err(BotAddServiceError::Unavailable)
                        })?
                        .map_err(|error| ProtocolAcceptError::from_err(error))?;
                write_wire_body(stream.send_mut(), &response, PREVIEW_TIMEOUT)
                    .await
                    .map_err(|error| ProtocolAcceptError::from_err(error))?;
            }
            MessageType::BotAddRequest => {
                let request = frame
                    .decode::<BotAddRequest>()
                    .map_err(|error| ProtocolAcceptError::from_err(error))?;
                let response =
                    tokio::time::timeout(ADD_TIMEOUT, self.service.add(peer, source, request))
                        .await
                        .map_err(|_| {
                            ProtocolAcceptError::from_err(BotAddServiceError::Unavailable)
                        })?
                        .map_err(|error| ProtocolAcceptError::from_err(error))?;
                write_wire_body(stream.send_mut(), &response, ADD_TIMEOUT)
                    .await
                    .map_err(|error| ProtocolAcceptError::from_err(error))?;
            }
            _ => {
                return Err(ProtocolAcceptError::from_err(BotAddServiceError::Refused));
            }
        }
        stream
            .finish_response(Duration::from_secs(10))
            .await
            .map_err(|error| ProtocolAcceptError::from_err(error))?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BotAddClientError {
    #[error(transparent)]
    Connect(#[from] crate::HubConnectError),
    #[error(transparent)]
    Stream(#[from] crate::HubStreamError),
    #[error(transparent)]
    Frame(#[from] crate::FrameIoError),
    #[error("the bot did not answer in time")]
    Timeout,
    #[error("the bot answered another request")]
    WrongRequest,
    #[error("the bot's answer was not the one expected")]
    WrongAnswer,
}

/// A bot refuses a connection at its inbound limits before reading any
/// request: one per endpoint, so a card's connection still closing when the
/// add dials refuses the add. Such a refusal is tried again a few times,
/// 200 to 400 ms apart (jittered, so clients refused together do not dial
/// again together); nothing was delivered, so trying again is safe.
const SLOT_RETRIES: usize = 5;
const SLOT_RETRY_MIN_MS: u64 = 200;
const SLOT_RETRY_JITTER_MS: u64 = 200;

/// One wait before dialing again: 200 ms plus up to 200 ms of jitter.
fn slot_retry_delay() -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| u64::from(since.subsec_nanos()));
    Duration::from_millis(SLOT_RETRY_MIN_MS + nanos % (SLOT_RETRY_JITTER_MS + 1))
}

/// Whether `error` is the bot's refusal at its inbound limits.
fn refused_at_inbound_limit(error: &BotAddClientError) -> bool {
    matches!(
        error,
        BotAddClientError::Stream(crate::HubStreamError::Connection(
            iroh::endpoint::ConnectionError::ApplicationClosed(close)
        )) if close.reason.as_ref() == crate::router::INBOUND_LIMIT_REASON
    )
}

/// Runs `attempt`, again while the bot refuses it at its inbound limits.
async fn retry_while_refused_at_limit<T, F, Fut>(mut attempt: F) -> Result<T, BotAddClientError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, BotAddClientError>>,
{
    let mut retries = 0;
    loop {
        match attempt().await {
            Err(error) if retries < SLOT_RETRIES && refused_at_inbound_limit(&error) => {
                retries += 1;
                tokio::time::sleep(slot_retry_delay()).await;
            }
            answer => return answer,
        }
    }
}

/// Asks one bot for its card.
pub async fn preview(
    endpoint: &IrohEndpoint,
    peer: IrohEndpointAddr,
    request: BotAddPreviewRequest,
) -> Result<BotAddPreviewResponse, BotAddClientError> {
    let expected = request.request_id;
    tokio::time::timeout(
        PREVIEW_TIMEOUT,
        retry_while_refused_at_limit(|| async {
            let connection = HubDialer::new(HubProtocol::BotAdd)
                .connect(endpoint, peer.clone())
                .await?;
            let mut stream = connection.open_bi().await?;
            write_wire_body(stream.send_mut(), &request, PREVIEW_TIMEOUT).await?;
            stream.finish_request()?;
            let response =
                crate::read_wire_body::<BotAddPreviewResponse>(stream.recv_mut(), PREVIEW_TIMEOUT)
                    .await?;
            if response.request_id != expected {
                return Err(BotAddClientError::WrongRequest);
            }
            stream.require_response_end(Duration::from_secs(10)).await?;
            connection.close(0u8.into(), b"bot add preview done");
            Ok(response)
        }),
    )
    .await
    .map_err(|_| BotAddClientError::Timeout)?
}

/// Sends one signed add request and waits for the bot's answer.
pub async fn add(
    endpoint: &IrohEndpoint,
    peer: IrohEndpointAddr,
    request: BotAddRequest,
) -> Result<BotAddResponse, BotAddClientError> {
    let expected = request.unsigned.request_id;
    tokio::time::timeout(
        ADD_TIMEOUT,
        retry_while_refused_at_limit(|| async {
            let connection = HubDialer::new(HubProtocol::BotAdd)
                .connect(endpoint, peer.clone())
                .await?;
            let mut stream = connection.open_bi().await?;
            write_wire_body(stream.send_mut(), &request, ADD_TIMEOUT).await?;
            stream.finish_request()?;
            let response =
                crate::read_wire_body::<BotAddResponse>(stream.recv_mut(), ADD_TIMEOUT).await?;
            if response.request_id != expected {
                return Err(BotAddClientError::WrongRequest);
            }
            stream.require_response_end(Duration::from_secs(10)).await?;
            connection.close(0u8.into(), b"bot add done");
            Ok(response)
        }),
    )
    .await
    .map_err(|_| BotAddClientError::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::endpoint::{ApplicationClose, ConnectionError};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn closed(reason: &[u8]) -> BotAddClientError {
        BotAddClientError::Stream(crate::HubStreamError::Connection(
            ConnectionError::ApplicationClosed(ApplicationClose {
                error_code: 0u8.into(),
                reason: reason.to_vec().into(),
            }),
        ))
    }

    #[test]
    fn the_wait_before_dialing_again_is_jittered_within_its_bounds() {
        for _ in 0..1_000 {
            let delay = slot_retry_delay();
            assert!(delay >= Duration::from_millis(200), "{delay:?}");
            assert!(delay <= Duration::from_millis(400), "{delay:?}");
        }
    }

    #[test]
    fn only_the_inbound_limit_refusal_is_tried_again() {
        assert!(refused_at_inbound_limit(&closed(
            crate::router::INBOUND_LIMIT_REASON
        )));
        assert!(!refused_at_inbound_limit(&closed(
            b"inbound handler failed"
        )));
        assert!(!refused_at_inbound_limit(&BotAddClientError::Timeout));
    }

    /// The card's connection still closing refuses the add once or twice;
    /// the add goes through once the bot let the old one go.
    #[tokio::test]
    async fn an_add_refused_at_the_limit_goes_through_on_a_later_try() {
        let tries = AtomicUsize::new(0);
        let answer = retry_while_refused_at_limit(|| async {
            if tries.fetch_add(1, Ordering::Relaxed) < 2 {
                Err(closed(crate::router::INBOUND_LIMIT_REASON))
            } else {
                Ok(7)
            }
        })
        .await;
        assert_eq!(answer.unwrap(), 7);
        assert_eq!(tries.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn the_tries_are_bounded_and_other_errors_end_at_once() {
        let tries = AtomicUsize::new(0);
        let refused = retry_while_refused_at_limit(|| async {
            tries.fetch_add(1, Ordering::Relaxed);
            Err::<(), _>(closed(crate::router::INBOUND_LIMIT_REASON))
        })
        .await;
        assert!(refused.is_err());
        assert_eq!(tries.load(Ordering::Relaxed), SLOT_RETRIES + 1);

        let tries = AtomicUsize::new(0);
        let failed = retry_while_refused_at_limit(|| async {
            tries.fetch_add(1, Ordering::Relaxed);
            Err::<(), _>(BotAddClientError::WrongAnswer)
        })
        .await;
        assert!(matches!(failed, Err(BotAddClientError::WrongAnswer)));
        assert_eq!(tries.load(Ordering::Relaxed), 1);
    }
}
