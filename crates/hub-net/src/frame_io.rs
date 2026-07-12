use std::time::Duration;

use hub_core::{
    codec::{
        CanonicalWireError, CanonicalWireErrorV2, WireBodyV1, WireBodyV2, decode_canonical_body,
        decode_canonical_body_v2, encode_canonical_body, encode_canonical_body_v2,
    },
    frame::{
        FRAME_HEADER_LEN, FRAME_HEADER_V2_LEN, FrameError, FrameErrorV2, FrameHeader, FrameHeaderV2,
    },
    message::{MessageType, MessageTypeV2},
};
use iroh::endpoint::{ReadExactError, RecvStream, SendStream, VarInt, WriteError};
use tokio::time::timeout;

#[derive(Debug, PartialEq, Eq)]
pub struct OwnedFrame {
    header: FrameHeader,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OwnedFrameV2 {
    header: FrameHeaderV2,
    body: Vec<u8>,
}

impl OwnedFrameV2 {
    #[must_use]
    pub const fn header(&self) -> FrameHeaderV2 {
        self.header
    }

    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn decode<T: WireBodyV2>(&self) -> Result<T, FrameIoError> {
        if self.header.message_type() != T::MESSAGE_TYPE {
            return Err(FrameIoError::UnexpectedMessageTypeV2 {
                actual: self.header.message_type(),
            });
        }
        decode_canonical_body_v2(&self.body).map_err(FrameIoError::CanonicalV2)
    }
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

    pub fn decode<T: WireBodyV1>(&self) -> Result<T, FrameIoError> {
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
    let result = timeout(deadline, async {
        let mut header_bytes = [0_u8; FRAME_HEADER_LEN];
        recv.read_exact(&mut header_bytes)
            .await
            .map_err(FrameIoError::ReadHeader)?;
        let header = FrameHeader::decode(&header_bytes).map_err(FrameIoError::Frame)?;
        if !allowed.contains(&header.message_type()) {
            return Err(FrameIoError::UnexpectedMessageType {
                actual: header.message_type(),
            });
        }

        let mut body = vec![0_u8; header.body_len() as usize];
        recv.read_exact(&mut body)
            .await
            .map_err(FrameIoError::ReadBody)?;
        Ok(OwnedFrame { header, body })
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

pub async fn read_v1_frame<T: WireBodyV1>(
    recv: &mut RecvStream,
    deadline: Duration,
) -> Result<T, FrameIoError> {
    read_frame(recv, &[T::MESSAGE_TYPE], deadline)
        .await?
        .decode()
}

pub async fn write_v1_frame<T: WireBodyV1>(
    send: &mut SendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    write_frame(send, T::MESSAGE_TYPE, &body, deadline).await
}

pub async fn read_frame_v2(
    recv: &mut RecvStream,
    allowed: &[MessageTypeV2],
    deadline: Duration,
) -> Result<OwnedFrameV2, FrameIoError> {
    let result = timeout(deadline, async {
        let mut header_bytes = [0_u8; FRAME_HEADER_V2_LEN];
        recv.read_exact(&mut header_bytes)
            .await
            .map_err(FrameIoError::ReadHeader)?;
        let header = FrameHeaderV2::decode(&header_bytes).map_err(FrameIoError::FrameV2)?;
        if !allowed.contains(&header.message_type()) {
            return Err(FrameIoError::UnexpectedMessageTypeV2 {
                actual: header.message_type(),
            });
        }
        let mut body = vec![0_u8; header.body_len() as usize];
        recv.read_exact(&mut body)
            .await
            .map_err(FrameIoError::ReadBody)?;
        Ok(OwnedFrameV2 { header, body })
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

pub async fn write_v2_frame<T: WireBodyV2>(
    send: &mut SendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body_v2(value).map_err(FrameIoError::CanonicalV2)?;
    let header = FrameHeaderV2::new(T::MESSAGE_TYPE, body.len()).map_err(FrameIoError::FrameV2)?;
    let result = timeout(deadline, async {
        send.write_all(&header.encode())
            .await
            .map_err(FrameIoError::Write)?;
        send.write_all(&body).await.map_err(FrameIoError::Write)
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
    #[error("unexpected V2 message type on this protocol: {actual:?}")]
    UnexpectedMessageTypeV2 { actual: MessageTypeV2 },
    #[error(transparent)]
    Frame(FrameError),
    #[error(transparent)]
    FrameV2(FrameErrorV2),
    #[error(transparent)]
    Canonical(CanonicalWireError),
    #[error(transparent)]
    CanonicalV2(CanonicalWireErrorV2),
}

fn frame_abort_code() -> VarInt {
    VarInt::from_u32(0x100)
}
