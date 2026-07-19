//! Bounded recorded and live audio primitives.
//!
//! Initial recorded-audio profile has no initial cropping beyond Opus
//! `pre_skip`: packets cannot continue across pages, non-final audio-page
//! granules advance by exact 20 ms packet counts, and only final packet may be
//! end-trimmed.

mod recorded;

pub use recorded::{
    AudioChannels, DecodedRecordedAudio, FRAME_DURATION_MS, FRAME_SAMPLES_PER_CHANNEL,
    MAX_AUDIO_PACKETS, MAX_DECODED_PCM_BYTES, MAX_OGG_PAGES, MAX_OPUS_PACKET_BYTES,
    MAX_RECORDED_AUDIO_BYTES, MAX_RECORDED_SAMPLES_PER_CHANNEL, OPUS_ENCODER_SCRATCH_BYTES,
    RECORDED_AUDIO_MEDIA_TYPE, RecordedAudioError, RecordedAudioInfo, SAMPLE_RATE_HZ,
    StreamingDecodeControl, StreamingDecodeOutcome, decode_recorded_audio,
    decode_recorded_audio_streaming, encode_recorded_audio, inspect_recorded_audio,
};
