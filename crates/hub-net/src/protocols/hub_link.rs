//! Adapter for already resource-admitted Hub connections; never dials Iroh directly.

use crate::{
    AuthenticatedTransportPeer, HubConnection, ScopedControlledRecv, ScopedControlledRecvStream,
    ScopedControlledSend, ScopedControlledSendStream, ScopedLink, ScopedLinkClosed,
    ScopedLinkError, ScopedLinkFuture, ScopedLinkTransport, ScopedRecvStream, ScopedSendStream,
};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Generic controlled-stream access to an already admitted Hub connection.
pub(crate) struct HubLink(pub(crate) Arc<HubConnection>);
impl ScopedLink for HubLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        AuthenticatedTransportPeer::from_connection(&self.0)
    }
    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        let mut output = [0; 32];
        self.0
            .export_keying_material(&mut output, label, context)
            .map_err(|_| ScopedLinkError::ExporterUnavailable)?;
        Ok(output)
    }
    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        Box::pin(async move {
            let (send, recv) = self.open_bi_controlled().await?;
            Ok((
                Box::pin(send) as ScopedSendStream,
                Box::pin(recv) as ScopedRecvStream,
            ))
        })
    }
    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        Box::pin(async move {
            let (send, recv) = self.accept_bi_controlled().await?;
            Ok((
                Box::pin(send) as ScopedSendStream,
                Box::pin(recv) as ScopedRecvStream,
            ))
        })
    }
    fn open_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move {
            let stream = self.0.open_bi().await.map_err(stream_error)?;
            Ok(controlled(stream))
        })
    }
    fn accept_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move {
            let stream = self.0.accept_bi().await.map_err(stream_error)?;
            Ok(controlled(stream))
        })
    }
    fn close(&self, code: u32, reason: &[u8]) {
        self.0.close(code.into(), reason);
    }
    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        Box::pin(async move {
            self.0.closed().await;
            ScopedLinkClosed {
                code: 0,
                reason: Vec::new(),
            }
        })
    }
    fn source_ip(&self) -> Option<std::net::IpAddr> {
        self.0.selected_transport().direct_ip
    }
    fn transport(&self) -> Option<ScopedLinkTransport> {
        Some(ScopedLinkTransport {
            path: self.0.selected_transport().path,
            rtt_ms: self
                .0
                .selected_rtt()
                .and_then(|value| u32::try_from(value.as_millis()).ok()),
        })
    }
}

fn controlled(
    stream: crate::HubBiStream,
) -> (ScopedControlledSendStream, ScopedControlledRecvStream) {
    let (send, recv) = stream.into_parts();
    (
        Box::pin(FinishedSend(Some(send))),
        Box::pin(ControlledRecv(recv)),
    )
}

// Handing buffered bytes and FIN to QUIC completes the application's response
// reservation. The peer's acknowledgement must not hold scheduling capacity.
struct FinishedSend(Option<crate::HubSendStream>);
impl ScopedControlledSend for FinishedSend {
    fn reset(&mut self, code: u32) -> std::io::Result<()> {
        match self.0.take() {
            Some(mut stream) => stream
                .send_mut()
                .reset(code.into())
                .map_err(std::io::Error::other),
            None => Ok(()),
        }
    }
}
impl AsyncWrite for FinishedSend {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.0.as_mut() {
            Some(stream) => Pin::new(stream).poll_write(cx, bytes),
            None => Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into())),
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.0.as_mut() {
            Some(stream) => Pin::new(stream).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(match self.0.take() {
            Some(mut stream) => stream.send_mut().finish().map_err(std::io::Error::other),
            None => Ok(()),
        })
    }
}

struct ControlledRecv(crate::HubRecvStream);
impl ScopedControlledRecv for ControlledRecv {
    fn stop(&mut self, code: u32) -> std::io::Result<()> {
        self.0
            .recv_mut()
            .stop(code.into())
            .map_err(std::io::Error::other)
    }
}
impl AsyncRead for ControlledRecv {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, bytes)
    }
}

fn stream_error(error: crate::HubStreamError) -> ScopedLinkError {
    match error {
        crate::HubStreamError::Resource(crate::ProtocolResourceError::StreamLimit) => {
            ScopedLinkError::StreamRefused
        }
        crate::HubStreamError::Connection(error) => ScopedLinkError::Connection(error),
        other => ScopedLinkError::Io(std::io::Error::other(other)),
    }
}
