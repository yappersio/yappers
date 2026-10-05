//! A share's sound (`docs/design/screen-share.md`, "Stream audio").
//!
//! ## Sharing
//!
//! The platform captures what the system plays, less this app's own sound,
//! and hands it over one 20 ms stereo frame at a time
//! ([`super::ScreenShareUseCases::push_audio`]), which the share takes at
//! once or drops: the capture never waits. While the share carries sound it
//! encodes each frame (Opus, stereo, 96 kbit/s), signs it as it signs a video
//! frame -- numbered apart from the video, never a keyframe -- and hands it to
//! each of its children with the video, ahead of it in the link's queue
//! (`sender.rs`). Digital silence is not sent: a viewer plays the gap as the
//! silence it was.
//!
//! ## Watching
//!
//! A viewer checks a sound frame as it checks a video frame, relays it to its
//! own children, and plays it through the voice mix as one more source, at
//! the stream volume, which no person's volume touches
//! ([`StreamAudioOutput`]). A hidden stage pauses the video only: its sound
//! goes on. Deafening silences it with every other voice; muting the
//! microphone never touches it.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hub_audio::{
    DecodedPlayout, FLAG_DISCONTINUOUS, FRAME_TIMESTAMP_STEP_US, LivePlayoutEngine, MediaBinding,
    MediaDatagram, PeerVolume, STREAM_AUDIO_FRAME_SAMPLES, StreamAudioEncoder, downmix_to_mono,
    is_digital_silence,
};
use hub_core::{video_media::StreamPeer, wire::AudioCodecProfile};
use tokio::time::Instant;

use super::{EncodedVideoFrame, ScreenShareError, frame::ShareFrame};

/// One 20 ms frame of what the system plays, as the platform captured it:
/// 960 samples a channel at 48 kHz, left and right interleaved.
#[derive(Clone, PartialEq, Eq)]
pub struct StreamAudioFrame {
    pcm: Vec<i16>,
    capture_timestamp_us: u64,
}

impl StreamAudioFrame {
    /// `pcm` at `capture_timestamp_us` on the capture's clock, which moves
    /// 20 ms a frame while the capture runs without a break. Refused as an
    /// invalid frame unless it is one stereo 20 ms frame at a nonzero time.
    pub fn new(pcm: Vec<i16>, capture_timestamp_us: u64) -> Result<Self, ScreenShareError> {
        if pcm.len() != STREAM_AUDIO_FRAME_SAMPLES || capture_timestamp_us == 0 {
            return Err(ScreenShareError::InvalidFrame);
        }
        Ok(Self {
            pcm,
            capture_timestamp_us,
        })
    }
}

impl std::fmt::Debug for StreamAudioFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StreamAudioFrame")
            .field("samples", &self.pcm.len())
            .field("capture_timestamp_us", &self.capture_timestamp_us)
            .finish()
    }
}

/// The sound of the share this device is live with: its encoder and the
/// number of its next frame.
pub(super) struct ShareAudio {
    encoder: StreamAudioEncoder,
    next_sequence: u64,
}

impl ShareAudio {
    /// `None` when no encoder starts: the share goes on without sound.
    pub(super) fn new() -> Option<Self> {
        match StreamAudioEncoder::new() {
            Ok(encoder) => Some(Self {
                encoder,
                next_sequence: 0,
            }),
            Err(error) => {
                tracing::debug!(?error, "screen share: the sound encoder did not start");
                None
            }
        }
    }

    /// `frame` encoded, with its number: `None` for digital silence and for
    /// a frame the encoder refused, neither of which uses a number.
    pub(super) fn encode(&mut self, frame: &StreamAudioFrame) -> Option<(u64, EncodedVideoFrame)> {
        if is_digital_silence(&frame.pcm) {
            return None;
        }
        let payload = match self.encoder.encode(&frame.pcm) {
            Ok(payload) => payload,
            Err(error) => {
                tracing::debug!(?error, "screen share: a sound frame did not encode");
                return None;
            }
        };
        let sequence = self.next_sequence;
        self.next_sequence = sequence.saturating_add(1);
        Some((
            sequence,
            EncodedVideoFrame {
                keyframe: false,
                capture_timestamp_us: frame.capture_timestamp_us,
                codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
                payload,
            },
        ))
    }
}

/// Where the sound of the stream this device watches plays: the runtime's
/// hubs put its frames in, and the voice session's mix takes one out every
/// 20 ms ([`Self::next_frame`]). It holds one stream at a time, the watch of
/// the newest hub, in a stream's jitter buffer -- half a second at most, its
/// delay rising after a stall up to 400 ms (`hub_audio::JitterProfile`) --
/// and the stream volume, which outlasts every watch.
pub(crate) struct StreamAudioOutput {
    state: Mutex<OutputState>,
}

struct OutputState {
    source: Option<OutputSource>,
    volume: PeerVolume,
}

/// The stream that plays now: whose, from which hub, and its playout.
struct OutputSource {
    hub: u64,
    sharer: StreamPeer,
    generation: u64,
    playout: LivePlayoutEngine,
    started: Instant,
    /// The newest frame queued, and its capture time.
    newest: Option<(u64, u64)>,
}

impl Default for StreamAudioOutput {
    fn default() -> Self {
        Self {
            state: Mutex::new(OutputState {
                source: None,
                volume: PeerVolume::default(),
            }),
        }
    }
}

/// The playout binding of one share's sound: its generation, never zero.
fn binding_of(generation: u64) -> MediaBinding {
    let mut session_id = [0_u8; 16];
    session_id[..8].copy_from_slice(&generation.to_le_bytes());
    MediaBinding {
        session_id,
        transport_epoch: 1,
    }
}

impl StreamAudioOutput {
    fn state(&self) -> MutexGuard<'_, OutputState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hub `hub` watches `watched` -- a sharer and its share -- or nothing.
    /// The newest hub (`current`) takes the output over; an older one only
    /// lets go of what it held.
    pub(super) fn follow(&self, hub: u64, current: bool, watched: Option<(StreamPeer, u64)>) {
        let mut state = self.state();
        let held = state
            .source
            .as_ref()
            .map(|source| (source.hub, source.sharer, source.generation));
        match watched {
            Some((sharer, generation)) if current => {
                if held == Some((hub, sharer, generation)) {
                    return;
                }
                state.source = match LivePlayoutEngine::stereo_stream(binding_of(generation)) {
                    Ok(playout) => Some(OutputSource {
                        hub,
                        sharer,
                        generation,
                        playout,
                        started: Instant::now(),
                        newest: None,
                    }),
                    Err(error) => {
                        tracing::debug!(?error, "screen share: the stream's sound did not start");
                        None
                    }
                };
            }
            _ => {
                if held.is_some_and(|(holder, _, _)| holder == hub) {
                    state.source = None;
                }
            }
        }
    }

    /// Queues one sound frame of `sharer`'s share `generation`, which hub
    /// `hub` checked; nothing for a stream that does not play here.
    pub(super) fn push(&self, hub: u64, sharer: StreamPeer, generation: u64, frame: &ShareFrame) {
        let mut state = self.state();
        let Some(source) = state.source.as_mut().filter(|source| {
            (source.hub, source.sharer, source.generation) == (hub, sharer, generation)
        }) else {
            return;
        };
        let sequence = frame.sequence();
        let capture_timestamp_us = frame.origin.capture_timestamp_us;
        if capture_timestamp_us == 0 {
            return;
        }
        // The capture paused before this frame -- silence was not sent, or
        // the platform's capture restarted -- when its time is further on
        // than its number says.
        let resumes = match source.newest {
            Some((newest, newest_us)) if sequence > newest => {
                let expected = newest_us
                    .saturating_add((sequence - newest).saturating_mul(FRAME_TIMESTAMP_STEP_US));
                capture_timestamp_us.abs_diff(expected) > FRAME_TIMESTAMP_STEP_US
            }
            Some(_) => false,
            None => true,
        };
        if source.newest.is_none_or(|(newest, _)| sequence > newest) {
            source.newest = Some((sequence, capture_timestamp_us));
        }
        let arrival_us = u64::try_from(source.started.elapsed().as_micros())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let datagram = MediaDatagram {
            binding: binding_of(generation),
            flags: if resumes { FLAG_DISCONTINUOUS } else { 0 },
            sequence,
            capture_timestamp_us,
            payload: frame.payload().to_vec(),
        };
        // A frame the buffer refuses -- too late, a duplicate, a time out of
        // line -- is dropped, as a lost one is.
        let _ = source.playout.push_at(datagram, arrival_us);
    }

    /// The stream's next 20 ms, folded to one channel for the voice mix;
    /// `None` while nothing plays.
    pub(crate) fn next_frame(&self) -> Option<Vec<i16>> {
        let mut state = self.state();
        let source = state.source.as_mut()?;
        match source.playout.pop() {
            Ok(DecodedPlayout::Frame { pcm, .. }) => Some(downmix_to_mono(&pcm)),
            Ok(DecodedPlayout::Waiting) => None,
            Err(error) => {
                tracing::debug!(?error, "screen share: the stream's sound did not play");
                None
            }
        }
    }

    /// The stream's next 20 ms as [`Self::next_frame`] takes it, told as the
    /// frame that played and how; `None` while nothing plays.
    #[cfg(test)]
    pub(super) fn next_played(&self) -> Option<(u64, hub_audio::PlayoutSource)> {
        let mut state = self.state();
        match state.source.as_mut()?.playout.pop() {
            Ok(DecodedPlayout::Frame {
                sequence, source, ..
            }) => Some((sequence, source)),
            Ok(DecodedPlayout::Waiting) | Err(_) => None,
        }
    }

    pub(crate) fn volume(&self) -> PeerVolume {
        self.state().volume
    }

    pub(super) fn set_volume(&self, volume: PeerVolume) {
        self.state().volume = volume;
    }

    /// Whether a stream's sound is set to play now.
    #[cfg(test)]
    pub(super) fn is_playing(&self) -> bool {
        self.state().source.is_some()
    }
}
