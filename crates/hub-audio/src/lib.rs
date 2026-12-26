//! Bounded live audio primitives: the voice and stream-sound media path.

mod adaptation;
mod chain;
mod echo;
mod gate;
mod live_codec;
mod media;
mod meter;
mod mixer;
mod neteq_playout;
mod processing;
mod realtime;
mod receive_gain;
mod session;
mod sound_clip;
mod sound_player;
mod stream_audio;
mod tuning;

pub use adaptation::{
    Adaptation, AdaptationDecision, AdaptationError, DIRECT_INITIAL_BITRATE_BPS,
    DIRECT_MAX_BITRATE_BPS, DIRECT_MIN_BITRATE_BPS, DIRECT_ROBUST_MIN_BITRATE_BPS, EncoderSettings,
    INITIAL_BITRATE_BPS, MAX_BITRATE_BPS, MIN_BITRATE_BPS, RECEIVER_REPORT_INTERVAL_MS,
    RECEIVER_REPORT_MAX_FRAMES, RECEIVER_REPORT_MAX_JITTER_MS, RECEIVER_REPORT_MAX_QUEUE_FRAMES,
    RECEIVER_REPORT_MAX_RTT_MS, ReceiverReport, SPACE_MAX_BITRATE_BPS,
};
pub use chain::{CAPTURE_HOLD_SAMPLES, CaptureChain, ProcessedCapture};
pub use echo::{EchoReference, EchoReport};
pub use gate::{
    GATE_ATTACK_SAMPLES, GATE_HOLD_FRAMES, GATE_RELEASE_SAMPLES, VoiceGate, frame_level,
};
pub use live_codec::{LiveCodecError, LiveEncoder};
pub use media::{
    FLAG_DISCONTINUOUS, FLAG_FEC, FLAG_RED, FRAME_DURATION_MS, FRAME_SAMPLES_PER_CHANNEL,
    FRAME_TIMESTAMP_STEP_US, MAX_MEDIA_PAYLOAD_BYTES, MEDIA_HEADER_BYTES, MediaBinding,
    MediaDatagram, MediaDatagramError, SAMPLE_RATE_HZ, decode_media_datagram,
    encode_media_datagram,
};
pub use meter::{CaptureMeter, MeterReading, level_dbov};
pub use mixer::{MAX_MIX_SAMPLE, MAX_MIXED_VOICES, MAX_PEER_GAIN_PERCENT, PeerVolume, VoiceMixer};
pub use neteq_playout::{
    DecodedPlayout, NetEqPlayout, NetEqPlayoutError, OPUS_PAYLOAD_TYPE, PlayoutProfile,
    PlayoutPush, PlayoutSource, PlayoutStats, RED_PAYLOAD_TYPE, ReceiveInterval, red_payload,
};
pub use processing::{
    AudioChannels, EchoStats, NoiseSuppressionLevel, OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES,
    VoiceProcessingConfig, VoiceProcessingError, VoiceProcessor, pcm16_to_float,
};
pub use realtime::AudioThreadPriority;
pub use receive_gain::ReceiveGain;
pub use sound_clip::{
    NormalisedClip, SOUND_CLIP_FADE_MS, SOUND_CLIP_MAX_BYTES, SOUND_CLIP_MAX_MS,
    SOUND_CLIP_MAX_SOURCE_BYTES, SOUND_CLIP_MIN_MS, SOUND_CLIP_TARGET_LUFS,
    SOUND_CLIP_TRUE_PEAK_DBTP, SoundClip, SoundClipError, SoundClipTrim, decode_sound_clip,
    encode_sound_clip, normalise, prepare_sound_clip,
};
pub use sound_player::SoundPlayer;

pub use session::{
    DROPPED_LINK_RETRY_FRAMES, EncodedVoiceFrame, VoiceBitrate, VoiceLinkId, VoiceMediaError,
    VoiceReceiver, VoiceRecipient, VoiceSender,
};
pub use stream_audio::{
    STREAM_AUDIO_BITRATE_BPS, STREAM_AUDIO_CHANNELS, STREAM_AUDIO_FRAME_SAMPLES,
    StreamAudioEncoder, downmix_to_mono, is_digital_silence,
};
pub use tuning::{MAX_GATE_SENSITIVITY, SharedTuning, VoiceTuning};
