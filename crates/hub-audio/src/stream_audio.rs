//! A screen share's sound (T13, `docs/design/screen-share.md`, "Stream
//! audio"): Opus, stereo, 48 kHz, 20 ms frames at 96 kbit/s, tuned for
//! whatever the shared apps play rather than for a voice. The viewer plays it
//! through its voice mix, which is mono, so a decoded frame is folded down to
//! one channel there ([`downmix_to_mono`]).

use ropus::{Application, Bitrate, Channels, Encoder, FrameDuration, Signal};

use crate::{FRAME_SAMPLES_PER_CHANNEL, LiveCodecError, MAX_MEDIA_PAYLOAD_BYTES, SAMPLE_RATE_HZ};

/// The bitrate a share's sound is encoded at.
pub const STREAM_AUDIO_BITRATE_BPS: u32 = 96_000;
/// Channels of a share's sound, interleaved left then right.
pub const STREAM_AUDIO_CHANNELS: usize = 2;
/// Samples of one 20 ms frame of a share's sound, both channels.
pub const STREAM_AUDIO_FRAME_SAMPLES: usize = FRAME_SAMPLES_PER_CHANNEL * STREAM_AUDIO_CHANNELS;

/// Encodes a share's sound one 20 ms stereo frame at a time.
pub struct StreamAudioEncoder {
    encoder: Encoder,
}

impl StreamAudioEncoder {
    pub fn new() -> Result<Self, LiveCodecError> {
        let encoder = Encoder::builder(SAMPLE_RATE_HZ, Channels::Stereo, Application::Audio)
            .frame_duration(FrameDuration::Ms20)
            .bitrate(Bitrate::Bits(STREAM_AUDIO_BITRATE_BPS))
            .signal(Signal::Music)
            .vbr(true)
            .vbr_constraint(true)
            .build()
            .map_err(|_| LiveCodecError::Setup)?;
        Ok(Self { encoder })
    }

    /// One packet of at most [`MAX_MEDIA_PAYLOAD_BYTES`] for
    /// [`STREAM_AUDIO_FRAME_SAMPLES`] interleaved samples.
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, LiveCodecError> {
        if pcm.len() != STREAM_AUDIO_FRAME_SAMPLES {
            return Err(LiveCodecError::PcmFrameSize);
        }
        let mut packet = [0_u8; MAX_MEDIA_PAYLOAD_BYTES];
        let encoded = self
            .encoder
            .encode(pcm, &mut packet)
            .map_err(|_| LiveCodecError::Encode)?;
        if encoded == 0 || encoded > MAX_MEDIA_PAYLOAD_BYTES {
            return Err(LiveCodecError::PacketSize);
        }
        Ok(packet[..encoded].to_vec())
    }
}

/// Whether `pcm` is nothing but zeros: what the system plays while nothing
/// sounds, which a share does not send.
#[must_use]
pub fn is_digital_silence(pcm: &[i16]) -> bool {
    pcm.iter().all(|sample| *sample == 0)
}

/// Folds interleaved stereo `pcm` into one channel, each sample the mean of
/// its left and right.
#[must_use]
pub fn downmix_to_mono(pcm: &[i16]) -> Vec<i16> {
    pcm.chunks_exact(STREAM_AUDIO_CHANNELS)
        .map(|pair| {
            let sum = i32::from(pair[0]) + i32::from(pair[1]);
            // The mean of two samples always fits one.
            i16::try_from(sum / 2).unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodedPlayout, LivePlayoutEngine, MediaBinding, MediaDatagram};

    /// 20 ms of a tone in the left channel and silence in the right.
    fn left_tone(frame: usize) -> Vec<i16> {
        (0..FRAME_SAMPLES_PER_CHANNEL)
            .flat_map(|index| {
                let t = (frame * FRAME_SAMPLES_PER_CHANNEL + index) as f32 / 48_000.0;
                let left = (f32::sin(t * 440.0 * std::f32::consts::TAU) * 12_000.0) as i16;
                [left, 0]
            })
            .collect()
    }

    fn binding() -> MediaBinding {
        MediaBinding {
            session_id: [7; 16],
            transport_epoch: 1,
        }
    }

    #[test]
    fn a_stereo_frame_encodes_within_the_bound_and_plays_back_as_mono() {
        let mut encoder = StreamAudioEncoder::new().unwrap();
        let mut playout = LivePlayoutEngine::stereo_stream(binding()).unwrap();
        for frame in 0..10_u64 {
            let packet = encoder
                .encode(&left_tone(usize::try_from(frame).unwrap()))
                .unwrap();
            assert!(!packet.is_empty() && packet.len() <= MAX_MEDIA_PAYLOAD_BYTES);
            playout
                .push(MediaDatagram {
                    binding: binding(),
                    flags: 0,
                    sequence: frame,
                    capture_timestamp_us: 1 + frame * 20_000,
                    payload: packet,
                })
                .unwrap();
        }
        let mut loudest = 0_i32;
        for _ in 0..10 {
            if let DecodedPlayout::Frame { pcm, .. } = playout.pop().unwrap() {
                assert_eq!(pcm.len(), STREAM_AUDIO_FRAME_SAMPLES);
                let mono = downmix_to_mono(&pcm);
                assert_eq!(mono.len(), FRAME_SAMPLES_PER_CHANNEL);
                loudest = loudest.max(mono.iter().map(|s| i32::from(*s).abs()).max().unwrap());
            }
        }
        assert!(loudest > 1_000, "the tone is heard, at {loudest}");
    }

    #[test]
    fn a_frame_of_another_size_is_refused() {
        let mut encoder = StreamAudioEncoder::new().unwrap();
        assert_eq!(
            encoder.encode(&[0; FRAME_SAMPLES_PER_CHANNEL]),
            Err(LiveCodecError::PcmFrameSize)
        );
    }

    #[test]
    fn a_downmix_is_the_mean_of_both_channels_and_never_overflows() {
        assert_eq!(
            downmix_to_mono(&[i16::MAX, i16::MAX, i16::MIN, i16::MIN, 100, -300]),
            [i16::MAX, i16::MIN, -100]
        );
        assert!(is_digital_silence(&[0; STREAM_AUDIO_FRAME_SAMPLES]));
        assert!(!is_digital_silence(&[0, 0, 1, 0]));
    }
}
