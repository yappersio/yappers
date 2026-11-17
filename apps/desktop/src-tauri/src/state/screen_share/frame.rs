//! The frame message between the webview and the share (T13, SS3): one
//! `ArrayBuffer` holding a small binary header and the encoded frame, both
//! when the encoder pushes a frame (`screen_share_push_frames`) and when a
//! watch delivers one to the decoder (the frames channel). Frames never go
//! through JSON.
//!
//! ## Layout
//!
//! 40 bytes, little-endian, then the payload:
//!
//! | Bytes | Field |
//! |---|---|
//! | 0 | version, 1 |
//! | 1 | flags: bit 0 is the keyframe flag, the rest must be 0 |
//! | 2 | codec: the wire registry's code, 2 for H.264 (Annex B) or 3 for VP8 |
//! | 3 | track: 1 camera, 2 screen |
//! | 4 | encoding: 0 main, 1 low |
//! | 5 | temporal id |
//! | 6..8 | reserved, 0 |
//! | 8..16 | share generation, `u64` |
//! | 16..24 | sequence, `u64`: the encoder's frame count; a viewer's frame has its wire sequence |
//! | 24..32 | capture timestamp in microseconds, `u64` |
//! | 32..40 | capture Unix time in microseconds, `u64`: 0 in a pushed frame, the publisher's stamp in a viewer's frame |
//!
//! `src/bridge/screenShareFrame.ts` writes and reads the same layout.
//!
//! ## The push gate
//!
//! Frames reach the share in order, in batches (`screen_share_push_frames`).
//! One [`PushGate`] per encoding keeps the chain a viewer decodes sound: it
//! turns back a frame of another share, turns back a frame that is not newer
//! than the last, and after any frame the share refused it turns back every
//! frame up to the next keyframe.

use hub_core::video_media::TrackKind;
use hub_core::wire::AudioCodecProfile;

/// The bytes before a frame's payload.
pub(crate) const FRAME_HEADER_BYTES: usize = 40;

const FRAME_HEADER_VERSION: u8 = 1;
const FLAG_KEYFRAME: u8 = 1;

/// The encodings this build's local frame message names.
pub(crate) const MAX_FRAME_ENCODINGS: u8 = 2;

/// A frame's header (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameHeader {
    pub(crate) keyframe: bool,
    pub(crate) codec: AudioCodecProfile,
    pub(crate) track: TrackKind,
    pub(crate) encoding: u8,
    pub(crate) temporal: u8,
    pub(crate) generation: u64,
    pub(crate) sequence: u64,
    pub(crate) timestamp_us: u64,
    pub(crate) capture_unix_us: u64,
}

/// Why a frame message is no frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameHeaderError {
    Short,
    Version,
    Flags,
    Reserved,
    /// Not a video codec of the wire registry.
    Codec,
    /// A track the local frame message does not name.
    Track,
    /// An encoding the local frame message does not name.
    Encoding,
}

impl FrameHeader {
    /// The header and the payload behind it in `message`.
    pub(crate) fn parse(message: &[u8]) -> Result<(Self, &[u8]), FrameHeaderError> {
        let (header, payload) = message
            .split_first_chunk::<FRAME_HEADER_BYTES>()
            .ok_or(FrameHeaderError::Short)?;
        if header[0] != FRAME_HEADER_VERSION {
            return Err(FrameHeaderError::Version);
        }
        if header[1] & !FLAG_KEYFRAME != 0 {
            return Err(FrameHeaderError::Flags);
        }
        if header[6] != 0 || header[7] != 0 {
            return Err(FrameHeaderError::Reserved);
        }
        let codec = AudioCodecProfile::from_code(u16::from(header[2]))
            .filter(|codec| codec.is_video())
            .ok_or(FrameHeaderError::Codec)?;
        let track = TrackKind::from_code(header[3]).map_err(|_| FrameHeaderError::Track)?;
        if !track.is_known() {
            return Err(FrameHeaderError::Track);
        }
        if header[4] >= MAX_FRAME_ENCODINGS {
            return Err(FrameHeaderError::Encoding);
        }
        Ok((
            Self {
                keyframe: header[1] & FLAG_KEYFRAME != 0,
                codec,
                track,
                encoding: header[4],
                temporal: header[5],
                generation: read_u64(header, 8),
                sequence: read_u64(header, 16),
                timestamp_us: read_u64(header, 24),
                capture_unix_us: read_u64(header, 32),
            },
            payload,
        ))
    }

    /// The message that carries `payload` behind this header.
    pub(crate) fn message(&self, payload: &[u8]) -> Vec<u8> {
        let mut message = Vec::with_capacity(FRAME_HEADER_BYTES + payload.len());
        message.push(FRAME_HEADER_VERSION);
        message.push(if self.keyframe { FLAG_KEYFRAME } else { 0 });
        // A video codec's code is 2 or 3 (checked by `parse`, and by the share
        // for every frame it hands out).
        message.push(u8::try_from(self.codec.code()).unwrap_or(0));
        message.push(self.track.code());
        message.push(self.encoding);
        message.push(self.temporal);
        message.extend_from_slice(&[0, 0]);
        message.extend_from_slice(&self.generation.to_le_bytes());
        message.extend_from_slice(&self.sequence.to_le_bytes());
        message.extend_from_slice(&self.timestamp_us.to_le_bytes());
        message.extend_from_slice(&self.capture_unix_us.to_le_bytes());
        message.extend_from_slice(payload);
        message
    }
}

fn read_u64(header: &[u8; FRAME_HEADER_BYTES], at: usize) -> u64 {
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&header[at..at + 8]);
    u64::from_le_bytes(bytes)
}

/// What the gate says of one pushed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    /// A frame of a share that is not the live one.
    Stale,
    /// Turned back: the encoder's next frame should be a keyframe.
    Skip,
    /// Hand it to the share.
    Take,
}

/// The order and the chain of one encoding's pushed frames (see the module
/// doc).
#[derive(Debug)]
pub(crate) struct PushGate {
    generation: u64,
    last_sequence: Option<u64>,
    awaiting_keyframe: bool,
}

impl PushGate {
    /// The gate of the share numbered `generation`: it takes nothing before
    /// the first keyframe.
    pub(crate) const fn new(generation: u64) -> Self {
        Self {
            generation,
            last_sequence: None,
            awaiting_keyframe: true,
        }
    }

    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn admit(&mut self, header: &FrameHeader) -> Admission {
        if header.generation != self.generation {
            return Admission::Stale;
        }
        if self
            .last_sequence
            .is_some_and(|last| header.sequence <= last)
        {
            // A frame that came late, or twice: the chain after the one that
            // was skipped for it cannot be decoded.
            self.awaiting_keyframe = true;
            return Admission::Skip;
        }
        self.last_sequence = Some(header.sequence);
        if self.awaiting_keyframe && !header.keyframe {
            return Admission::Skip;
        }
        self.awaiting_keyframe = false;
        Admission::Take
    }

    /// The share did not take a frame the gate admitted.
    pub(crate) fn refused(&mut self) {
        self.awaiting_keyframe = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(generation: u64, sequence: u64, keyframe: bool) -> FrameHeader {
        FrameHeader {
            keyframe,
            codec: AudioCodecProfile::H264_ANNEXB,
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            generation,
            sequence,
            timestamp_us: 33_000 * sequence,
            capture_unix_us: 0,
        }
    }

    #[test]
    fn a_frame_message_reads_back_as_written() {
        let written = FrameHeader {
            keyframe: true,
            codec: AudioCodecProfile::VP8,
            track: TrackKind::CAMERA,
            encoding: 1,
            temporal: 2,
            generation: u64::MAX - 7,
            sequence: 42,
            timestamp_us: 1_234_567,
            capture_unix_us: 1_765_000_000_000_000,
        };
        let message = written.message(&[9, 8, 7]);
        assert_eq!(message.len(), FRAME_HEADER_BYTES + 3);
        let (read, payload) = FrameHeader::parse(&message).unwrap();
        assert_eq!(read, written);
        assert_eq!(payload, &[9, 8, 7]);
    }

    #[test]
    fn the_header_layout_is_the_documented_one() {
        let message = header(0x0102_0304_0506_0708, 5, true).message(&[]);
        assert_eq!(&message[..8], &[1, 1, 2, 2, 0, 0, 0, 0]);
        assert_eq!(&message[8..16], &[8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(&message[16..24], &5_u64.to_le_bytes());
        assert_eq!(&message[24..32], &165_000_u64.to_le_bytes());
        assert_eq!(&message[32..40], &0_u64.to_le_bytes());
    }

    #[test]
    fn a_message_that_is_no_frame_is_refused_with_its_reason() {
        let good = header(1, 1, false).message(&[1]);
        assert_eq!(
            FrameHeader::parse(&good[..FRAME_HEADER_BYTES - 1]),
            Err(FrameHeaderError::Short)
        );
        let mut bad = good.clone();
        bad[0] = 2;
        assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Version));
        let mut bad = good.clone();
        bad[1] = 0b10;
        assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Flags));
        let mut bad = good.clone();
        bad[6] = 1;
        assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Reserved));
        for codec in [0, 1, 4, 255] {
            let mut bad = good.clone();
            bad[2] = codec;
            assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Codec));
        }
        for track in [0, 3, 255] {
            let mut bad = good.clone();
            bad[3] = track;
            assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Track));
        }
        for encoding in [MAX_FRAME_ENCODINGS, 255] {
            let mut bad = good.clone();
            bad[4] = encoding;
            assert_eq!(FrameHeader::parse(&bad), Err(FrameHeaderError::Encoding));
        }
        // A header alone is a frame with an empty payload; the share refuses it.
        let (_, payload) = FrameHeader::parse(&good[..FRAME_HEADER_BYTES]).unwrap();
        assert!(payload.is_empty());
    }

    #[test]
    fn the_gate_takes_nothing_before_the_first_keyframe() {
        let mut gate = PushGate::new(7);
        assert_eq!(gate.admit(&header(7, 1, false)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 2, true)), Admission::Take);
        assert_eq!(gate.admit(&header(7, 3, false)), Admission::Take);
        assert_eq!(gate.generation(), 7);
    }

    #[test]
    fn the_gate_turns_back_the_frames_of_another_share() {
        let mut gate = PushGate::new(7);
        assert_eq!(gate.admit(&header(8, 1, true)), Admission::Stale);
        assert_eq!(gate.admit(&header(6, 1, true)), Admission::Stale);
        assert_eq!(gate.admit(&header(7, 1, true)), Admission::Take);
    }

    #[test]
    fn a_frame_that_is_not_newer_turns_the_gate_to_the_next_keyframe() {
        let mut gate = PushGate::new(7);
        assert_eq!(gate.admit(&header(7, 5, true)), Admission::Take);
        assert_eq!(gate.admit(&header(7, 6, false)), Admission::Take);
        // Frame 4 arrives late; 7 follows it, and a keyframe numbered 6 is a repeat.
        assert_eq!(gate.admit(&header(7, 4, false)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 7, false)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 6, true)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 8, true)), Admission::Take);
        assert_eq!(gate.admit(&header(7, 9, false)), Admission::Take);
    }

    #[test]
    fn frames_the_encoder_skipped_do_not_stop_the_chain() {
        let mut gate = PushGate::new(7);
        assert_eq!(gate.admit(&header(7, 1, true)), Admission::Take);
        // The encoder's own frame numbers may skip: it drops frames to hold
        // its frame rate.
        assert_eq!(gate.admit(&header(7, 3, false)), Admission::Take);
    }

    #[test]
    fn a_frame_the_share_refused_holds_back_the_frames_up_to_a_keyframe() {
        let mut gate = PushGate::new(7);
        assert_eq!(gate.admit(&header(7, 1, true)), Admission::Take);
        assert_eq!(gate.admit(&header(7, 2, false)), Admission::Take);
        gate.refused();
        assert_eq!(gate.admit(&header(7, 3, false)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 4, false)), Admission::Skip);
        assert_eq!(gate.admit(&header(7, 5, true)), Admission::Take);
        assert_eq!(gate.admit(&header(7, 6, false)), Admission::Take);
    }
}
