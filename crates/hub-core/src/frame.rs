use crate::{limits::max_body_bytes, message::MessageType};

pub use crate::limits::HEADER_BYTES as FRAME_HEADER_LEN;

pub const FRAME_MAGIC: [u8; 4] = *b"HUB\0";
pub const WIRE_VERSION: u16 = 1;
pub const FRAME_FLAGS: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    wire_version: u16,
    message_type: MessageType,
    flags: u32,
    body_len: u32,
}

impl FrameHeader {
    pub fn new(message_type: MessageType, body_len: usize) -> Result<Self, FrameError> {
        if MessageType::is_transcript_only(message_type.code()) {
            return Err(FrameError::TranscriptOnlyMessageType(message_type.code()));
        }
        let max = max_body_bytes(message_type);
        if body_len > max {
            return Err(FrameError::BodyTooLarge {
                message_type,
                actual: body_len,
                max,
            });
        }

        let body_len = u32::try_from(body_len)
            .map_err(|_| FrameError::BodyLengthOverflow { actual: body_len })?;

        Ok(Self {
            wire_version: WIRE_VERSION,
            message_type,
            flags: FRAME_FLAGS,
            body_len,
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        if bytes.len() < FRAME_HEADER_LEN {
            return Err(FrameError::HeaderTooShort {
                actual: bytes.len(),
            });
        }

        if bytes[..4] != FRAME_MAGIC {
            return Err(FrameError::InvalidMagic);
        }

        let wire_version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if wire_version != WIRE_VERSION {
            return Err(FrameError::UnsupportedVersion(wire_version));
        }

        let message_code = u16::from_be_bytes([bytes[6], bytes[7]]);
        if MessageType::is_reserved(message_code) {
            return Err(FrameError::ReservedMessageType(message_code));
        }
        if MessageType::is_transcript_only(message_code) {
            return Err(FrameError::TranscriptOnlyMessageType(message_code));
        }
        let message_type = MessageType::from_code(message_code)
            .ok_or(FrameError::UnknownMessageType(message_code))?;

        let flags = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if flags != FRAME_FLAGS {
            return Err(FrameError::UnsupportedFlags(flags));
        }

        let body_len = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let max = max_body_bytes(message_type);
        if body_len as usize > max {
            return Err(FrameError::BodyTooLarge {
                message_type,
                actual: body_len as usize,
                max,
            });
        }

        Ok(Self {
            wire_version,
            message_type,
            flags,
            body_len,
        })
    }

    #[must_use]
    pub const fn wire_version(self) -> u16 {
        self.wire_version
    }

    #[must_use]
    pub const fn message_type(self) -> MessageType {
        self.message_type
    }

    #[must_use]
    pub const fn flags(self) -> u32 {
        self.flags
    }

    #[must_use]
    pub const fn body_len(self) -> u32 {
        self.body_len
    }

    #[must_use]
    pub fn encode(self) -> [u8; FRAME_HEADER_LEN] {
        let mut bytes = [0_u8; FRAME_HEADER_LEN];
        bytes[..4].copy_from_slice(&FRAME_MAGIC);
        bytes[4..6].copy_from_slice(&self.wire_version.to_be_bytes());
        bytes[6..8].copy_from_slice(&self.message_type.code().to_be_bytes());
        bytes[8..12].copy_from_slice(&self.flags.to_be_bytes());
        bytes[12..16].copy_from_slice(&self.body_len.to_be_bytes());
        bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowedFrame<'a> {
    pub header: FrameHeader,
    pub body: &'a [u8],
}

pub fn decode_frame(bytes: &[u8]) -> Result<BorrowedFrame<'_>, FrameError> {
    let header = FrameHeader::decode(bytes)?;
    let body = &bytes[FRAME_HEADER_LEN..];
    let declared = header.body_len as usize;

    if body.len() != declared {
        return Err(FrameError::BodyLengthMismatch {
            declared,
            actual: body.len(),
        });
    }

    Ok(BorrowedFrame { header, body })
}

pub fn encode_frame(message_type: MessageType, body: &[u8]) -> Result<Vec<u8>, FrameError> {
    let header = FrameHeader::new(message_type, body.len())?;
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + body.len());
    frame.extend_from_slice(&header.encode());
    frame.extend_from_slice(body);
    Ok(frame)
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame header is truncated: {actual} < {FRAME_HEADER_LEN}")]
    HeaderTooShort { actual: usize },
    #[error("frame magic is invalid")]
    InvalidMagic,
    #[error("wire version is unsupported: {0}")]
    UnsupportedVersion(u16),
    /// A code this build does not know: the reader stops at it, and the codec reports the frame
    /// as unknown (`CanonicalWireError::Unknown`), never as malformed.
    #[error("message type is unknown: {0}")]
    UnknownMessageType(u16),
    /// A retired message type's code ([`MessageType::RESERVED_CODES`]): refused as invalid, never
    /// read as a newer build's unknown type.
    #[error("message type is retired and reserved: {0}")]
    ReservedMessageType(u16),
    /// A message type that exists only as a signature/AAD transcript label: its code is signed,
    /// but no frame of it is written or read.
    #[error("message type is transcript-only and carries no frame: {0}")]
    TranscriptOnlyMessageType(u16),
    #[error("frame flags are unsupported: {0:#010x}")]
    UnsupportedFlags(u32),
    #[error("frame body is too large for {message_type:?}: {actual} > {max}")]
    BodyTooLarge {
        message_type: MessageType,
        actual: usize,
        max: usize,
    },
    #[error("frame body length does not fit u32: {actual}")]
    BodyLengthOverflow { actual: usize },
    #[error("frame body length mismatch: declared {declared}, actual {actual}")]
    BodyLengthMismatch { declared: usize, actual: usize },
}
