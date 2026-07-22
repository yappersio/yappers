use std::time::Duration;

use hub_core::{
    codec::{CanonicalWireError, WireBody, decode_canonical_body, encode_canonical_body},
    frame::{FRAME_HEADER_LEN, FrameError, FrameHeader},
    message::MessageType,
};
use iroh::endpoint::{ReadExactError, RecvStream, SendStream, VarInt, WriteError};
use tokio::time::timeout;

use crate::{AuthorityTransferPermit, ProtocolResourceError};

#[derive(Debug, PartialEq, Eq)]
pub struct OwnedFrame {
    header: FrameHeader,
    body: Vec<u8>,
}

impl OwnedFrame {
    #[must_use]
    pub const fn header(&self) -> FrameHeader {
        self.header
    }

    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn decode<T: WireBody>(&self) -> Result<T, FrameIoError> {
        if self.header.message_type() != T::MESSAGE_TYPE {
            return Err(FrameIoError::UnexpectedMessageType {
                actual: self.header.message_type(),
            });
        }
        decode_canonical_body(&self.body).map_err(FrameIoError::Canonical)
    }
}

/// Reads exactly one frame. The deadline covers header and body together.
pub async fn read_frame(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_inner(recv, allowed, deadline, false, None)
        .await?
        .ok_or(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)))
}

/// Reads one authority page frame after reserving its declared bytes.
///
/// Call only for inbound paged authority. The supplied permit retains every
/// successful reservation until its owner drops it after trusted use ends.
pub async fn read_frame_with_authority_admission(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
    admission: &mut AuthorityTransferPermit,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_inner(recv, allowed, deadline, false, Some(admission))
        .await?
        .ok_or(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)))
}

/// Reads one frame, or returns `None` when the peer cleanly finishes before
/// starting another frame.
pub async fn read_frame_or_eof(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
) -> Result<Option<OwnedFrame>, FrameIoError> {
    read_frame_inner(recv, allowed, deadline, true, None).await
}

async fn read_frame_inner(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
    allow_eof: bool,
    mut authority_admission: Option<&mut AuthorityTransferPermit>,
) -> Result<Option<OwnedFrame>, FrameIoError> {
    let result = timeout(deadline, async {
        let mut header_bytes = [0_u8; FRAME_HEADER_LEN];
        match recv.read_exact(&mut header_bytes).await {
            Ok(()) => {}
            Err(ReadExactError::FinishedEarly(0)) if allow_eof => return Ok(None),
            Err(error) => return Err(FrameIoError::ReadHeader(error)),
        }
        let header = FrameHeader::decode(&header_bytes).map_err(FrameIoError::Frame)?;
        if !allowed.contains(&header.message_type()) {
            return Err(FrameIoError::UnexpectedMessageType {
                actual: header.message_type(),
            });
        }

        if let Some(admission) = authority_admission.as_deref_mut() {
            let bytes = FRAME_HEADER_LEN
                .checked_add(header.body_len() as usize)
                .ok_or(ProtocolResourceError::AuthorityTransferByteLimit)?;
            admission.reserve_frame_bytes(bytes)?;
        }

        let mut body = vec![0_u8; header.body_len() as usize];
        recv.read_exact(&mut body)
            .await
            .map_err(FrameIoError::ReadBody)?;
        Ok(Some(OwnedFrame { header, body }))
    })
    .await;
    match result {
        Ok(Ok(frame)) => Ok(frame),
        Ok(Err(error)) => {
            let _ = recv.stop(frame_abort_code());
            Err(error)
        }
        Err(_) => {
            let _ = recv.stop(frame_abort_code());
            Err(FrameIoError::ReadTimeout)
        }
    }
}

/// Writes exactly one frame without finishing the stream. The caller may send
/// another frame or finish after receiving its protocol response.
pub async fn write_frame(
    send: &mut SendStream,
    message_type: MessageType,
    body: &[u8],
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let header = FrameHeader::new(message_type, body.len()).map_err(FrameIoError::Frame)?;
    let result = timeout(deadline, async {
        send.write_all(&header.encode())
            .await
            .map_err(FrameIoError::Write)?;
        send.write_all(body).await.map_err(FrameIoError::Write)
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            let _ = send.reset(frame_abort_code());
            Err(error)
        }
        Err(_) => {
            let _ = send.reset(frame_abort_code());
            Err(FrameIoError::WriteTimeout)
        }
    }
}

pub async fn read_wire_body<T: WireBody>(
    recv: &mut RecvStream,
    deadline: Duration,
) -> Result<T, FrameIoError> {
    read_frame(recv, &[T::MESSAGE_TYPE], deadline)
        .await?
        .decode()
}

pub async fn write_wire_body<T: WireBody>(
    send: &mut SendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    write_frame(send, T::MESSAGE_TYPE, &body, deadline).await
}

#[derive(Debug, thiserror::Error)]
pub enum FrameIoError {
    #[error("frame read deadline elapsed")]
    ReadTimeout,
    #[error("frame write deadline elapsed")]
    WriteTimeout,
    #[error("failed to read frame header: {0}")]
    ReadHeader(ReadExactError),
    #[error("failed to read frame body: {0}")]
    ReadBody(ReadExactError),
    #[error("failed to write frame: {0}")]
    Write(WriteError),
    #[error("unexpected message type on this protocol: {actual:?}")]
    UnexpectedMessageType { actual: MessageType },
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error(transparent)]
    Frame(FrameError),
    #[error(transparent)]
    Canonical(CanonicalWireError),
}

fn frame_abort_code() -> VarInt {
    VarInt::from_u32(0x100)
}
