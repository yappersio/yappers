//! The sealed voice frame: a one-byte flags field, its sequence and capture
//! time, then the Opus payload. The seal already binds the session and the
//! frame arrives on its own link's connection, so nothing else needs naming.
use thiserror::Error;

pub const SAMPLE_RATE_HZ: u32 = 48_000;
pub const FRAME_DURATION_MS: u16 = 20;
pub const FRAME_SAMPLES_PER_CHANNEL: usize = 960;

pub const MEDIA_HEADER_BYTES: usize = 17;
pub const MAX_MEDIA_PAYLOAD_BYTES: usize = 1_000;
pub const FRAME_TIMESTAMP_STEP_US: u64 = 20_000;
pub const FLAG_FEC: u16 = 1 << 0;
pub const FLAG_DISCONTINUOUS: u16 = 1 << 1;
pub const KNOWN_MEDIA_FLAGS: u16 = FLAG_FEC | FLAG_DISCONTINUOUS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaBinding {
    pub session_id: [u8; 16],
    pub transport_epoch: u32,
}

impl MediaBinding {
    pub fn validate(self) -> Result<(), MediaDatagramError> {
        if self.session_id == [0; 16] {
            return Err(MediaDatagramError::ZeroSessionId);
        }
        if self.transport_epoch == 0 {
            return Err(MediaDatagramError::ZeroTransportEpoch);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaDatagram {
    pub binding: MediaBinding,
    pub flags: u16,
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    pub payload: Vec<u8>,
}

impl MediaDatagram {
    pub fn validate(&self) -> Result<(), MediaDatagramError> {
        self.binding.validate()?;
        if self.flags & !KNOWN_MEDIA_FLAGS != 0 {
            return Err(MediaDatagramError::UnknownFlags(self.flags));
        }
        if self.capture_timestamp_us == 0 {
            return Err(MediaDatagramError::ZeroCaptureTimestamp);
        }
        if self.payload.is_empty() || self.payload.len() > MAX_MEDIA_PAYLOAD_BYTES {
            return Err(MediaDatagramError::PayloadSize(self.payload.len()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum MediaDatagramError {
    #[error("media datagram is shorter than its fixed header")]
    Truncated,
    #[error("media datagram contains unknown flags {0:#06x}")]
    UnknownFlags(u16),
    #[error("media session id cannot be zero")]
    ZeroSessionId,
    #[error("media transport epoch cannot be zero")]
    ZeroTransportEpoch,
    #[error("media capture timestamp cannot be zero")]
    ZeroCaptureTimestamp,
    #[error("media payload size {0} is outside 1..=1000 bytes")]
    PayloadSize(usize),
}

pub fn encode_media_datagram(frame: &MediaDatagram) -> Result<Vec<u8>, MediaDatagramError> {
    frame.validate()?;
    let flags =
        u8::try_from(frame.flags).map_err(|_| MediaDatagramError::UnknownFlags(frame.flags))?;
    let mut data = Vec::with_capacity(MEDIA_HEADER_BYTES + frame.payload.len());
    data.push(flags);
    data.extend_from_slice(&frame.sequence.to_le_bytes());
    data.extend_from_slice(&frame.capture_timestamp_us.to_le_bytes());
    data.extend_from_slice(&frame.payload);
    Ok(data)
}

pub fn decode_media_datagram(
    data: &[u8],
    expected: MediaBinding,
) -> Result<MediaDatagram, MediaDatagramError> {
    expected.validate()?;
    if data.len() < MEDIA_HEADER_BYTES {
        return Err(MediaDatagramError::Truncated);
    }
    let flags = u16::from(data[0]);
    if flags & !KNOWN_MEDIA_FLAGS != 0 {
        return Err(MediaDatagramError::UnknownFlags(flags));
    }

    let payload_bytes = data.len() - MEDIA_HEADER_BYTES;
    if payload_bytes == 0 || payload_bytes > MAX_MEDIA_PAYLOAD_BYTES {
        return Err(MediaDatagramError::PayloadSize(payload_bytes));
    }

    let frame = MediaDatagram {
        binding: expected,
        flags,
        sequence: read_u64(data, 1),
        capture_timestamp_us: read_u64(data, 9),
        payload: data[MEDIA_HEADER_BYTES..].to_vec(),
    };
    frame.validate()?;
    Ok(frame)
}

fn read_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().expect("fixed header"))
}
