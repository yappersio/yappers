//! Bounded recorded and live audio primitives.
//!
//! Initial recorded-audio profile has no initial cropping beyond Opus
//! `pre_skip`: packets cannot continue across pages, non-final audio-page
//! granules advance by exact 20 ms packet counts, and only final packet may be
//! end-trimmed.

mod adaptation;
mod capture;
mod chain;
mod gate;
mod jitter;
mod lifecycle;
mod live_codec;
mod media;
mod meter;
mod mixer;
mod playout;
mod processing;
mod recorded;
mod session;
mod stream_audio;
mod tuning;

pub use adaptation::{
    Adaptation, AdaptationDecision, AdaptationError, EncoderSettings, INITIAL_BITRATE_BPS,
    MAX_BITRATE_BPS, MIN_BITRATE_BPS, RECEIVER_REPORT_INTERVAL_MS, RECEIVER_REPORT_MAX_FRAMES,
    RECEIVER_REPORT_MAX_JITTER_MS, RECEIVER_REPORT_MAX_RTT_MS, ReceiverReport,
};
pub use capture::{CaptureQueue, CaptureQueuePush, MAX_CAPTURE_QUEUE_FRAMES};
pub use chain::{CaptureChain, ProcessedCapture};
pub use gate::{GATE_HOLD_FRAMES, VoiceGate, frame_level};
pub use jitter::{
    INITIAL_PLAYOUT_TARGET_MS, JitterBuffer, JitterError, JitterProfile, JitterPush,
    MAX_JITTER_BUFFER_FRAMES, MAX_PLAYOUT_TARGET_MS, MIN_PLAYOUT_TARGET_MS, Playout,
    UNDERRUN_CONCEALMENT_FRAMES,
};
pub use lifecycle::{
    AudioLifecycleEnd, AudioLifecycleError, AudioLifecycleState, CaptureLifecycle, CaptureSubmit,
};
pub use live_codec::{LiveCodecError, LiveDecoder, LiveEncoder};
pub use media::{
    FLAG_DISCONTINUOUS, FLAG_FEC, FRAME_TIMESTAMP_STEP_US, KNOWN_MEDIA_FLAGS,
    MAX_MEDIA_PAYLOAD_BYTES, MEDIA_HEADER_BYTES, MEDIA_MAGIC, MEDIA_VERSION, MediaBinding,
    MediaDatagram, MediaDatagramError, decode_media_datagram, encode_media_datagram,
};
pub use meter::{CaptureMeter, MeterReading, level_dbov};
pub use mixer::{MAX_MIX_SAMPLE, MAX_PEER_GAIN_PERCENT, PeerVolume, VoiceMixer};
pub use playout::{DecodedPlayout, LivePlayoutEngine, LivePlayoutError, PlayoutSource};
pub use processing::{
    NoiseSuppressionLevel, OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES, VoiceProcessingConfig,
    VoiceProcessingError, VoiceProcessor, pcm16_to_float,
};

pub use recorded::{
    AudioChannels, DecodedRecordedAudio, FRAME_DURATION_MS, FRAME_SAMPLES_PER_CHANNEL,
    MAX_AUDIO_PACKETS, MAX_DECODED_PCM_BYTES, MAX_OGG_PAGES, MAX_OPUS_PACKET_BYTES,
    MAX_RECORDED_AUDIO_BYTES, MAX_RECORDED_SAMPLES_PER_CHANNEL, OPUS_ENCODER_SCRATCH_BYTES,
    RECORDED_AUDIO_MEDIA_TYPE, RecordedAudioError, RecordedAudioInfo, SAMPLE_RATE_HZ,
    StreamingDecodeControl, StreamingDecodeOutcome, decode_recorded_audio,
    decode_recorded_audio_streaming, encode_recorded_audio, inspect_recorded_audio,
};
pub use session::{
    DROPPED_LINK_RETRY_FRAMES, EncodedVoiceFrame, VoiceBitrate, VoiceLinkId, VoiceMediaError,
    VoiceReceiver, VoiceRecipient, VoiceSender,
};
pub use stream_audio::{
    STREAM_AUDIO_BITRATE_BPS, STREAM_AUDIO_CHANNELS, STREAM_AUDIO_FRAME_SAMPLES,
    StreamAudioEncoder, downmix_to_mono, is_digital_silence,
};
pub use tuning::{MAX_GATE_SENSITIVITY, SharedTuning, VoiceTuning};
