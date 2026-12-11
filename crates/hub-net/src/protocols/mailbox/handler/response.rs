//! One response encoding is validated, charged exactly, then handed to transport.

use super::{ClientError, framing};
use hub_core::{
    codec::{decode_canonical_body, encode_wire_frame},
    mailbox::{frame_decode::PayloadStatus, ids::CopyId, ops::FrameKind, replies::GetReply},
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// How much of a reply is handed to the transport at once, so its progress is visible.
const WRITE_CHUNK_BYTES: usize = 16 * 1024;

pub(super) struct EncodedResponse {
    frames: Vec<Vec<u8>>,
    bytes: usize,
}
impl EncodedResponse {
    pub(super) fn prepare(
        frames: Vec<hub_core::mailbox::ops::MailboxFrame>,
        id: [u8; 16],
        kind: FrameKind,
        expected: usize,
        get_ids: &[CopyId],
        maximum: usize,
    ) -> Result<Self, ClientError> {
        let refusal = frames.len() == 1
            && frames
                .first()
                .is_some_and(|frame| frame.kind == FrameKind::ERROR);
        if frames.is_empty()
            || frames.len() > super::super::policy::MAX_GET_RESULTS
            || (!refusal && frames.len() != expected)
        {
            return Err(ClientError::UnexpectedReply);
        }
        let mut encoded = Vec::with_capacity(frames.len());
        let mut bytes = 0_usize;
        for (index, frame) in frames.iter().enumerate() {
            if frame.request_id != id
                || (frame.kind != FrameKind::ERROR && frame.kind.code() != (kind.code() | 0x80))
            {
                return Err(ClientError::UnexpectedReply);
            }
            // The envelope is encoded once. Its already canonical payload bytes
            // are validated once; Get validation also checks positional binding.
            let encoded_frame = encode_wire_frame(frame)?;
            if frame.kind == FrameKind::GET_REPLY {
                let reply: GetReply = decode_canonical_body(frame.payload.as_slice())?;
                if usize::from(reply.index) != index
                    || reply.last != (index + 1 == expected)
                    || get_ids.get(index) != Some(&reply.id)
                {
                    return Err(ClientError::UnexpectedReply);
                }
            } else if !matches!(frame.payload_status(), PayloadStatus::Known) {
                return Err(ClientError::UnexpectedReply);
            }
            bytes = bytes
                .checked_add(encoded_frame.len())
                .ok_or(ClientError::Capacity)?;
            if bytes > maximum {
                return Err(ClientError::Capacity);
            }
            encoded.push(encoded_frame);
        }
        Ok(Self {
            frames: encoded,
            bytes,
        })
    }
    pub(super) const fn bytes(&self) -> usize {
        self.bytes
    }
    /// Writes every frame in chunks, counting each chunk on `progress` once the transport
    /// took it, so a reply that stops draining can be told apart from a slow one.
    pub(super) async fn write<W: AsyncWrite + Unpin + Send + ?Sized>(
        self,
        writer: &mut W,
        progress: &super::budget::Progress,
    ) -> Result<(), ClientError> {
        for frame in self.frames {
            for chunk in frame.chunks(WRITE_CHUNK_BYTES) {
                framing::write_encoded_frame(writer, chunk).await?;
                progress.wrote(chunk.len());
            }
        }
        writer.shutdown().await?;
        Ok(())
    }
}
