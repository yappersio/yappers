use thiserror::Error;

pub const SAMPLE_RATE_HZ: u32 = 48_000;
pub const FRAME_DURATION_MS: u16 = 20;
pub const FRAME_SAMPLES_PER_CHANNEL: usize = 960;

pub const MEDIA_MAGIC: [u8; 4] = *b"HAU1";
pub const MEDIA_VERSION: u16 = 1;
pub const MEDIA_HEADER_BYTES: usize = 48;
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
    #[error("invalid media datagram magic")]
    Magic,
    #[error("unsupported media datagram version {0}")]
    Version(u16),
    #[error("media datagram contains unknown flags {0:#06x}")]
    UnknownFlags(u16),
    #[error("media session id cannot be zero")]
    ZeroSessionId,
    #[error("media transport epoch cannot be zero")]
    ZeroTransportEpoch,
    #[error("media datagram belongs to a different session")]
    WrongSession,
    #[error("media datagram belongs to a different transport epoch")]
    WrongTransportEpoch,
    #[error("media capture timestamp cannot be zero")]
    ZeroCaptureTimestamp,
    #[error("media frame must contain exactly 960 samples per channel")]
    SamplesPerChannel,
    #[error("media payload size {0} is outside 1..=1000 bytes")]
    PayloadSize(usize),
    #[error("media datagram length does not match payload size")]
    SizeMismatch,
}

pub fn encode_media_datagram(frame: &MediaDatagram) -> Result<Vec<u8>, MediaDatagramError> {
    frame.validate()?;
    let payload_bytes = u16::try_from(frame.payload.len())
        .map_err(|_| MediaDatagramError::PayloadSize(frame.payload.len()))?;
    let mut data = Vec::with_capacity(MEDIA_HEADER_BYTES + frame.payload.len());
    data.extend_from_slice(&MEDIA_MAGIC);
    data.extend_from_slice(&MEDIA_VERSION.to_le_bytes());
    data.extend_from_slice(&frame.flags.to_le_bytes());
    data.extend_from_slice(&frame.binding.session_id);
    data.extend_from_slice(&frame.binding.transport_epoch.to_le_bytes());
    data.extend_from_slice(&frame.sequence.to_le_bytes());
    data.extend_from_slice(&frame.capture_timestamp_us.to_le_bytes());
    data.extend_from_slice(&(FRAME_SAMPLES_PER_CHANNEL as u16).to_le_bytes());
    data.extend_from_slice(&payload_bytes.to_le_bytes());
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
    if data[..4] != MEDIA_MAGIC {
        return Err(MediaDatagramError::Magic);
    }

    let version = read_u16(data, 4);
    if version != MEDIA_VERSION {
        return Err(MediaDatagramError::Version(version));
    }
    let flags = read_u16(data, 6);
    if flags & !KNOWN_MEDIA_FLAGS != 0 {
        return Err(MediaDatagramError::UnknownFlags(flags));
    }

    let mut session_id = [0; 16];
    session_id.copy_from_slice(&data[8..24]);
    if session_id != expected.session_id {
        return Err(MediaDatagramError::WrongSession);
    }
    let transport_epoch = read_u32(data, 24);
    if transport_epoch != expected.transport_epoch {
        return Err(MediaDatagramError::WrongTransportEpoch);
    }
    if read_u16(data, 44) as usize != FRAME_SAMPLES_PER_CHANNEL {
        return Err(MediaDatagramError::SamplesPerChannel);
    }

    let payload_bytes = read_u16(data, 46) as usize;
    if payload_bytes == 0 || payload_bytes > MAX_MEDIA_PAYLOAD_BYTES {
        return Err(MediaDatagramError::PayloadSize(payload_bytes));
    }
    if data.len() != MEDIA_HEADER_BYTES + payload_bytes {
        return Err(MediaDatagramError::SizeMismatch);
    }

    let frame = MediaDatagram {
        binding: expected,
        flags,
        sequence: read_u64(data, 28),
        capture_timestamp_us: read_u64(data, 36),
        payload: data[MEDIA_HEADER_BYTES..].to_vec(),
    };
    frame.validate()?;
    Ok(frame)
}

fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().expect("fixed header"))
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().expect("fixed header"))
}

fn read_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().expect("fixed header"))
}
