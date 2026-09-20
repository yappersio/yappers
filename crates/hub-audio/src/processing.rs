//! Voice-chat audio processing: echo cancellation, noise suppression, AGC2,
//! and a high-pass filter, built on the pure-Rust Sonora port of the WebRTC
//! audio processing module (APM).
//!
//! [`VoiceProcessor`] wraps a `sonora::AudioProcessing` pipeline configured
//! once at construction. Callers push the mixed playback (far-end reference)
//! through [`VoiceProcessor::process_render_10ms`] and the microphone signal
//! (near-end) through [`VoiceProcessor::process_capture_10ms`], one 10 ms
//! block at a time, matching the block size the APM pipeline is built
//! around. [`OpusFrameAssembler`] then pairs two processed 10 ms capture
//! blocks into one 20 ms PCM frame for [`crate::LiveEncoder::encode`], which
//! is how the rest of this crate's live path already frames Opus (see
//! [`crate::FRAME_SAMPLES_PER_CHANNEL`]).
//!
//! This module does not talk to any audio device or capture thread; wiring
//! it into a platform capture loop is left to the platform crate.

use sonora::config::{
    AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, MaxProcessingRate,
    NoiseSuppression, NoiseSuppressionLevel as SonoraNoiseSuppressionLevel, Pipeline,
};
use sonora::{AudioProcessing, StreamConfig};

use crate::{AudioChannels, FRAME_SAMPLES_PER_CHANNEL};

/// Lowest sample rate Sonora's `AudioProcessing` accepts.
const MIN_SAMPLE_RATE_HZ: u32 = 8_000;
/// Highest sample rate Sonora's `AudioProcessing` accepts.
const MAX_SAMPLE_RATE_HZ: u32 = 384_000;

/// Number of mono samples in one 10 ms block at [`crate::SAMPLE_RATE_HZ`],
/// i.e. one half of one 20 ms Opus frame ([`FRAME_SAMPLES_PER_CHANNEL`]).
pub const PROCESSING_BLOCK_SAMPLES: usize = FRAME_SAMPLES_PER_CHANNEL / 2;

/// Which processing stages [`VoiceProcessor`] runs on the 10 ms capture and
/// render blocks. Every stage defaults to enabled, which is the expected
/// voice-chat configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceProcessingConfig {
    /// Enables AEC3 echo cancellation, using the render stream as the
    /// far-end reference.
    pub echo_cancellation: bool,
    /// Enables noise suppression at the given aggressiveness; disabled
    /// entirely when `None`.
    pub noise_suppression: Option<NoiseSuppressionLevel>,
    /// Enables AGC2 (adaptive digital gain and limiter).
    pub automatic_gain_control: bool,
    /// Enables the full-band high-pass filter (removes DC offset / rumble).
    pub high_pass_filter: bool,
}

impl Default for VoiceProcessingConfig {
    fn default() -> Self {
        Self {
            echo_cancellation: true,
            noise_suppression: Some(NoiseSuppressionLevel::Moderate),
            automatic_gain_control: true,
            high_pass_filter: true,
        }
    }
}

/// Noise suppression aggressiveness.
///
/// Mirrors `sonora::config::NoiseSuppressionLevel`; kept as our own type so
/// Sonora stays an implementation detail of this module rather than part of
/// this crate's public API.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoiseSuppressionLevel {
    /// Approximately 6 dB of suppression.
    Low,
    /// Approximately 12 dB of suppression (default).
    Moderate,
    /// Approximately 18 dB of suppression.
    High,
    /// Approximately 21 dB of suppression.
    VeryHigh,
}

/// Errors returned by [`VoiceProcessor`] and [`OpusFrameAssembler`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum VoiceProcessingError {
    #[error("voice processing sample rate must be 8000-384000 Hz and a multiple of 100, got {0}")]
    InvalidSampleRate(u32),
    #[error("voice processing v0 only supports mono audio")]
    UnsupportedChannels,
    #[error("voice processing block must contain exactly {expected} samples, got {actual}")]
    BlockLength { expected: usize, actual: usize },
    #[error(transparent)]
    Backend(#[from] sonora::Error),
}

/// A preallocated echo cancellation / noise suppression / AGC2 / high-pass
/// pipeline for one voice call leg.
///
/// Construct once per call with [`VoiceProcessor::new`]; from then on,
/// [`process_render_10ms`](Self::process_render_10ms) and
/// [`process_capture_10ms`](Self::process_capture_10ms) run in constant
/// time with no heap allocation, so they are safe to call from a real-time
/// audio callback.
pub struct VoiceProcessor {
    apm: AudioProcessing,
    block_len: usize,
    capture_scratch: Vec<f32>,
    render_scratch: Vec<f32>,
}

impl VoiceProcessor {
    /// Builds the Sonora pipeline for one call leg.
    ///
    /// `sample_rate_hz` must be in `8_000..=384_000` and a multiple of 100
    /// so every 10 ms block has a whole number of samples; `channels` must
    /// currently be [`AudioChannels::Mono`] (stereo voice chat is not part
    /// of this slice).
    pub fn new(
        config: VoiceProcessingConfig,
        sample_rate_hz: u32,
        channels: AudioChannels,
    ) -> Result<Self, VoiceProcessingError> {
        if channels != AudioChannels::Mono {
            return Err(VoiceProcessingError::UnsupportedChannels);
        }
        if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&sample_rate_hz)
            || sample_rate_hz % 100 != 0
        {
            return Err(VoiceProcessingError::InvalidSampleRate(sample_rate_hz));
        }

        let stream = StreamConfig::new(sample_rate_hz, 1);
        let apm = AudioProcessing::builder()
            .config(build_apm_config(config))
            .capture_config(stream)
            .render_config(stream)
            .build();
        let block_len = (sample_rate_hz / 100) as usize;

        Ok(Self {
            apm,
            block_len,
            capture_scratch: vec![0.0; block_len],
            render_scratch: vec![0.0; block_len],
        })
    }

    /// Number of `f32` samples expected by
    /// [`process_render_10ms`](Self::process_render_10ms) and
    /// [`process_capture_10ms`](Self::process_capture_10ms): 10 ms of mono
    /// audio at the sample rate this processor was built with.
    #[must_use]
    pub const fn block_samples(&self) -> usize {
        self.block_len
    }

    /// Feeds one 10 ms block of the mixed audio about to reach the speaker,
    /// used as the echo-cancellation reference signal. `far_end` is read
    /// only; no allocation.
    pub fn process_render_10ms(&mut self, far_end: &[f32]) -> Result<(), VoiceProcessingError> {
        if far_end.len() != self.block_len {
            return Err(VoiceProcessingError::BlockLength {
                expected: self.block_len,
                actual: far_end.len(),
            });
        }
        self.apm
            .process_render_f32(&[far_end], &mut [self.render_scratch.as_mut_slice()])?;
        Ok(())
    }

    /// Processes one 10 ms microphone block in place: echo cancellation,
    /// noise suppression, AGC2, and the high-pass filter, per whichever
    /// stages [`VoiceProcessingConfig`] enabled. No allocation.
    pub fn process_capture_10ms(
        &mut self,
        near_end: &mut [f32],
    ) -> Result<(), VoiceProcessingError> {
        if near_end.len() != self.block_len {
            return Err(VoiceProcessingError::BlockLength {
                expected: self.block_len,
                actual: near_end.len(),
            });
        }
        let input: &[f32] = near_end;
        self.apm
            .process_capture_f32(&[input], &mut [self.capture_scratch.as_mut_slice()])?;
        near_end.copy_from_slice(&self.capture_scratch);
        Ok(())
    }

    /// Hints whether the processed capture output is currently used, e.g.
    /// the local microphone is muted and its output is being discarded.
    /// Some stages skip work while `false`. Purely a runtime toggle;
    /// forwarded to Sonora's own `set_capture_output_used`.
    pub fn set_capture_output_used(&mut self, used: bool) {
        self.apm.set_capture_output_used(used);
    }
}

/// Assembles two processed 10 ms capture blocks
/// ([`PROCESSING_BLOCK_SAMPLES`] mono `f32` samples each) into one 20 ms PCM
/// frame ([`FRAME_SAMPLES_PER_CHANNEL`] `i16` samples) ready for
/// [`crate::LiveEncoder::encode`].
///
/// Holds one preallocated frame buffer; pushing a block never allocates.
pub struct OpusFrameAssembler {
    frame: [i16; FRAME_SAMPLES_PER_CHANNEL],
    first_half_filled: bool,
}

impl OpusFrameAssembler {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            frame: [0; FRAME_SAMPLES_PER_CHANNEL],
            first_half_filled: false,
        }
    }

    /// Pushes one processed 10 ms block. Returns the completed 20 ms frame
    /// once every second block has been pushed, and `None` for the first
    /// block of each pair.
    pub fn push_block(
        &mut self,
        block: &[f32],
    ) -> Result<Option<[i16; FRAME_SAMPLES_PER_CHANNEL]>, VoiceProcessingError> {
        if block.len() != PROCESSING_BLOCK_SAMPLES {
            return Err(VoiceProcessingError::BlockLength {
                expected: PROCESSING_BLOCK_SAMPLES,
                actual: block.len(),
            });
        }
        let offset = if self.first_half_filled {
            PROCESSING_BLOCK_SAMPLES
        } else {
            0
        };
        for (dest, &sample) in self.frame[offset..offset + PROCESSING_BLOCK_SAMPLES]
            .iter_mut()
            .zip(block)
        {
            *dest = float_to_pcm16(sample);
        }

        if self.first_half_filled {
            self.first_half_filled = false;
            Ok(Some(self.frame))
        } else {
            self.first_half_filled = true;
            Ok(None)
        }
    }
}

impl Default for OpusFrameAssembler {
    fn default() -> Self {
        Self::new()
    }
}

/// Converts one `[-1.0, 1.0]` sample to `i16` PCM, matching the scale used
/// by WebRTC's own float/int16 conversion. Rust's `as` cast on floats
/// saturates rather than wrapping, so out-of-range input clamps instead of
/// aliasing.
fn float_to_pcm16(sample: f32) -> i16 {
    (sample * 32_768.0).round() as i16
}

/// Converts one `i16` PCM sample to the `[-1.0, 1.0]` scale
/// [`VoiceProcessor::process_render_10ms`] and
/// [`VoiceProcessor::process_capture_10ms`] expect, the inverse of the
/// scale this module uses to build processed [`OpusFrameAssembler`] output.
#[must_use]
pub fn pcm16_to_float(sample: i16) -> f32 {
    f32::from(sample) / 32_768.0
}

/// Translates [`VoiceProcessingConfig`] into Sonora's own `Config`.
fn build_apm_config(config: VoiceProcessingConfig) -> sonora::Config {
    sonora::Config {
        pipeline: Pipeline {
            // Process at the native 48 kHz rate this crate's live audio
            // path already uses, instead of Sonora's own 32 kHz default,
            // so AEC3/NS/AGC2 see full-band audio with no extra resampling
            // ahead of the Opus encoder.
            maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
            ..Pipeline::default()
        },
        echo_canceller: config.echo_cancellation.then(EchoCanceller::default),
        noise_suppression: config.noise_suppression.map(|level| NoiseSuppression {
            level: map_ns_level(level),
            ..NoiseSuppression::default()
        }),
        gain_controller2: config.automatic_gain_control.then(|| GainController2 {
            adaptive_digital: Some(AdaptiveDigital::default()),
            ..GainController2::default()
        }),
        high_pass_filter: config.high_pass_filter.then(HighPassFilter::default),
        ..sonora::Config::default()
    }
}

const fn map_ns_level(level: NoiseSuppressionLevel) -> SonoraNoiseSuppressionLevel {
    match level {
        NoiseSuppressionLevel::Low => SonoraNoiseSuppressionLevel::Low,
        NoiseSuppressionLevel::Moderate => SonoraNoiseSuppressionLevel::Moderate,
        NoiseSuppressionLevel::High => SonoraNoiseSuppressionLevel::High,
        NoiseSuppressionLevel::VeryHigh => SonoraNoiseSuppressionLevel::VeryHigh,
    }
}
