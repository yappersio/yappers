//! Optional typed per-stream refusal controls without changing existing byte-stream users.

#![deny(missing_docs)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

use super::{ScopedRecvStream, ScopedSendStream};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

mod memory;
pub(super) use memory::memory_direction;
#[cfg(test)]
mod tests;

/// An outbound stream that can abandon buffered data with an application code.
pub trait ScopedControlledSend: AsyncWrite + Send + Unpin {
    /// Resets only this direction. Unsupported adapters return `Unsupported`.
    fn reset(&mut self, code: u32) -> io::Result<()>;
}

/// An inbound stream that can refuse further data with an application code.
pub trait ScopedControlledRecv: AsyncRead + Send + Unpin {
    /// Stops only this direction. Unsupported adapters return `Unsupported`.
    fn stop(&mut self, code: u32) -> io::Result<()>;
}

/// A boxed outbound half with optional reset support.
pub type ScopedControlledSendStream = Pin<Box<dyn ScopedControlledSend>>;
/// A boxed inbound half with optional stop support.
pub type ScopedControlledRecvStream = Pin<Box<dyn ScopedControlledRecv>>;

/// A peer's application refusal of one stream, distinct from connection loss.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("scoped stream refused with code {code}")]
pub struct ScopedStreamReset {
    /// Application code carried by RESET_STREAM or STOP_SENDING.
    pub code: u32,
}

impl ScopedStreamReset {
    pub(super) fn into_io(self) -> io::Error {
        io::Error::new(io::ErrorKind::ConnectionReset, self)
    }
}

/// Extracts a typed per-stream application code from memory or QUIC I/O errors.
/// Connection loss and unrelated I/O failures return `None`.
pub fn scoped_stream_reset_code(error: &io::Error) -> Option<u32> {
    let cause = error.get_ref()?;
    if let Some(reset) = cause.downcast_ref::<ScopedStreamReset>() {
        return Some(reset.code);
    }
    let code = match cause.downcast_ref::<iroh::endpoint::ReadError>() {
        Some(iroh::endpoint::ReadError::Reset(code)) => Some(*code),
        _ => match cause.downcast_ref::<iroh::endpoint::WriteError>() {
            Some(iroh::endpoint::WriteError::Stopped(code)) => Some(*code),
            _ => None,
        },
    }?;
    u32::try_from(code.into_inner()).ok()
}

pub(super) fn without_controls(
    (send, recv): (ScopedSendStream, ScopedRecvStream),
) -> (ScopedControlledSendStream, ScopedControlledRecvStream) {
    (Box::pin(ByteSend(send)), Box::pin(ByteRecv(recv)))
}

pub(super) fn without_types(
    (send, recv): (ScopedControlledSendStream, ScopedControlledRecvStream),
) -> (ScopedSendStream, ScopedRecvStream) {
    (Box::pin(send), Box::pin(recv))
}

struct ByteSend(ScopedSendStream);
impl ScopedControlledSend for ByteSend {
    fn reset(&mut self, _code: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl AsyncWrite for ByteSend {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.as_mut().poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_shutdown(cx)
    }
}

struct ByteRecv(ScopedRecvStream);
impl ScopedControlledRecv for ByteRecv {
    fn stop(&mut self, _code: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl AsyncRead for ByteRecv {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_read(cx, bytes)
    }
}
