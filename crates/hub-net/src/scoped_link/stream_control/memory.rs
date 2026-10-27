//! Memory stream reset signals wake blocked reads and writes without closing a link.

use super::{
    ScopedControlledRecv, ScopedControlledRecvStream, ScopedControlledSend,
    ScopedControlledSendStream, ScopedRecvStream, ScopedSendStream, ScopedStreamReset,
};
use std::{
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub(in super::super) fn memory_direction(
    send: ScopedSendStream,
    recv: ScopedRecvStream,
) -> (ScopedControlledSendStream, ScopedControlledRecvStream) {
    let signal = Arc::new(Signal::default());
    (
        Box::pin(Send {
            inner: send,
            signal: signal.clone(),
        }),
        Box::pin(Recv {
            inner: recv,
            signal,
        }),
    )
}

#[derive(Default)]
struct Signal(Mutex<State>);
#[derive(Default)]
struct State {
    code: Option<u32>,
    reader: Option<Waker>,
    writer: Option<Waker>,
}
impl Signal {
    fn poll(&self, cx: &Context<'_>, reader: bool) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(code) = state.code {
            return Err(ScopedStreamReset { code }.into_io());
        }
        let slot = if reader {
            &mut state.reader
        } else {
            &mut state.writer
        };
        if slot
            .as_ref()
            .is_none_or(|waker| !waker.will_wake(cx.waker()))
        {
            *slot = Some(cx.waker().clone());
        }
        Ok(())
    }

    fn refuse(&self, code: u32) {
        let (reader, writer) = {
            let mut state = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.code.get_or_insert(code);
            (state.reader.take(), state.writer.take())
        };
        if let Some(waker) = reader {
            waker.wake();
        }
        if let Some(waker) = writer {
            waker.wake();
        }
    }
}

struct Send {
    inner: ScopedSendStream,
    signal: Arc<Signal>,
}
impl ScopedControlledSend for Send {
    fn reset(&mut self, code: u32) -> io::Result<()> {
        self.signal.refuse(code);
        Ok(())
    }
}
impl AsyncWrite for Send {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.signal.poll(cx, false)?;
        self.inner.as_mut().poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.signal.poll(cx, false)?;
        self.inner.as_mut().poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.signal.poll(cx, false)?;
        self.inner.as_mut().poll_shutdown(cx)
    }
}

struct Recv {
    inner: ScopedRecvStream,
    signal: Arc<Signal>,
}
impl ScopedControlledRecv for Recv {
    fn stop(&mut self, code: u32) -> io::Result<()> {
        self.signal.refuse(code);
        Ok(())
    }
}
impl AsyncRead for Recv {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.signal.poll(cx, true)?;
        self.inner.as_mut().poll_read(cx, bytes)
    }
}
