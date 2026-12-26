//! Voice-chat audio processing: AI noise suppression, echo cancellation,
//! noise suppression, AGC2, and a high-pass filter. The last four are the
//! pure-Rust Sonora port of the WebRTC audio processing module (APM); the
//! AI noise suppression is RNNoise, through the `nnnoiseless` crate (test
//! round 1, T17).
//!
//! [`VoiceProcessor`] wraps a `sonora::AudioProcessing` pipeline and, after
//! it, RNNoise when the AI noise suppression is on: AEC3, the WebRTC noise
//! suppression and AGC2 always see the raw microphone first, and RNNoise
//! never runs before the echo canceller, whose linear echo model a denoised
//! signal breaks (docs/audio/ses-motoru-onemli.md). Callers push the mixed playback (far-end reference)
//! through [`VoiceProcessor::process_render_10ms`] and the microphone signal
//! (near-end) through [`VoiceProcessor::process_capture_10ms`], one 10 ms
//! block at a time, matching the block size both stages are built around.
//! [`OpusFrameAssembler`] then pairs two processed 10 ms capture blocks into
//! one 20 ms PCM frame for [`crate::LiveEncoder::encode`], which is how the
//! rest of this crate's live path already frames Opus (see
//! [`crate::FRAME_SAMPLES_PER_CHANNEL`]).
//!
//! This module does not talk to any audio device or capture thread; wiring
//! it into a platform capture loop is left to the platform crate.

use nnnoiseless::DenoiseState;
use sonora::config::{
    AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, MaxProcessingRate,
    NoiseSuppression, NoiseSuppressionLevel as SonoraNoiseSuppressionLevel, Pipeline,
    TransparentModeType,
};
use sonora::{AudioProcessing, StreamConfig};

use crate::FRAME_SAMPLES_PER_CHANNEL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioChannels {
    Mono,
    Stereo,
}

impl AudioChannels {
    #[must_use]
    pub const fn count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }
}

/// Lowest sample rate Sonora's `AudioProcessing` accepts.
const MIN_SAMPLE_RATE_HZ: u32 = 8_000;
/// Highest sample rate Sonora's `AudioProcessing` accepts.
const MAX_SAMPLE_RATE_HZ: u32 = 384_000;

/// The one sample rate RNNoise works at.
const AI_SAMPLE_RATE_HZ: u32 = 48_000;
/// RNNoise takes and gives `f32` samples on the `i16` scale.
const AI_SAMPLE_SCALE: f32 = 32_768.0;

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
    /// Runs RNNoise on the APM's output, after echo cancellation, noise
    /// suppression and AGC2 (48 kHz only; off by default). The noise
    /// suppression above keeps its own level: RNNoise is an extra stage, never
    /// a stand-in run ahead of the echo canceller.
    pub ai_noise_suppression: bool,
    /// Enables AGC2 (adaptive digital gain and limiter).
    pub automatic_gain_control: bool,
    /// Enables the full-band high-pass filter (removes DC offset / rumble).
    pub high_pass_filter: bool,
}

impl Default for VoiceProcessingConfig {
    /// WebRTC's voice chain as Chrome ships it (docs/audio/reference-pipelines-2026-12-02.md):
    /// high-pass, echo cancellation, high noise suppression and adaptive gain, run in that
    /// order inside the APM; the AI noise suppression is an opt-in.
    fn default() -> Self {
        Self {
            echo_cancellation: true,
            noise_suppression: Some(NoiseSuppressionLevel::High),
            ai_noise_suppression: false,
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
    /// Approximately 12 dB of suppression.
    Moderate,
    /// Approximately 18 dB of suppression (default, as Chrome ships it).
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
    #[error("AI noise suppression only works at 48000 Hz, got {0}")]
    AiNoiseSuppressionRate(u32),
    #[error("voice processing block must contain exactly {expected} samples, got {actual}")]
    BlockLength { expected: usize, actual: usize },
    #[error(transparent)]
    Backend(#[from] sonora::Error),
}

/// RNNoise for one call leg: removes noise from 10 ms blocks at 48 kHz and
/// keeps its state from block to block.
struct AiNoiseSuppressor {
    state: Box<DenoiseState<'static>>,
    input: [f32; PROCESSING_BLOCK_SAMPLES],
    output: [f32; PROCESSING_BLOCK_SAMPLES],
    /// RNNoise's answer for the last block: near `1.0` for a voice, near
    /// `0.0` for noise.
    voice_probability: f32,
}

impl AiNoiseSuppressor {
    fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            input: [0.0; PROCESSING_BLOCK_SAMPLES],
            output: [0.0; PROCESSING_BLOCK_SAMPLES],
            voice_probability: 0.0,
        }
    }

    /// Denoises one block of `-1.0..=1.0` samples in place.
    fn denoise(&mut self, block: &mut [f32]) {
        for (scaled, sample) in self.input.iter_mut().zip(block.iter()) {
            *scaled = sample * AI_SAMPLE_SCALE;
        }
        self.voice_probability = self.state.process_frame(&mut self.output, &self.input);
        for (sample, denoised) in block.iter_mut().zip(&self.output) {
            *sample = (denoised / AI_SAMPLE_SCALE).clamp(-1.0, 1.0);
        }
    }
}

/// The echo canceller's own figures (AEC3's metrics).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EchoStats {
    /// Echo return loss: how much quieter the microphone hears the reference, in dB.
    pub return_loss_db: f32,
    /// Echo return loss enhancement: what the canceller's linear filter takes off on top, in dB.
    pub enhancement_db: f32,
    /// How far the echo runs behind the reference, as the canceller aligned them.
    pub delay_ms: i32,
}

/// A preallocated AI noise suppression / echo cancellation / noise
/// suppression / AGC2 / high-pass pipeline for one voice call leg.
///
/// Construct once per call with [`VoiceProcessor::new`]; from then on,
/// [`process_render_10ms`](Self::process_render_10ms) and
/// [`process_capture_10ms`](Self::process_capture_10ms) run in constant
/// time and allocate nothing themselves. The AI noise suppression can be
/// switched on and off while the call runs ([`set_config`](Self::set_config)).
pub struct VoiceProcessor {
    /// Boxed: tens of kilobytes, which every constructor of a voice session would copy.
    apm: Box<AudioProcessing>,
    config: VoiceProcessingConfig,
    sample_rate_hz: u32,
    block_len: usize,
    ai: Option<AiNoiseSuppressor>,
    capture_scratch: Vec<f32>,
    render_scratch: Vec<f32>,
}

impl VoiceProcessor {
    /// Builds the pipeline for one call leg.
    ///
    /// `sample_rate_hz` must be in `8_000..=384_000` and a multiple of 100
    /// so every 10 ms block has a whole number of samples, and exactly
    /// 48 000 with the AI noise suppression on; `channels` must currently be
    /// [`AudioChannels::Mono`] (stereo voice chat is not part of this
    /// slice).
    pub fn new(
        config: VoiceProcessingConfig,
        sample_rate_hz: u32,
        channels: AudioChannels,
    ) -> Result<Self, VoiceProcessingError> {
        if channels != AudioChannels::Mono {
            return Err(VoiceProcessingError::UnsupportedChannels);
        }
        if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&sample_rate_hz)
            || !sample_rate_hz.is_multiple_of(100)
        {
            return Err(VoiceProcessingError::InvalidSampleRate(sample_rate_hz));
        }
        if config.ai_noise_suppression && sample_rate_hz != AI_SAMPLE_RATE_HZ {
            return Err(VoiceProcessingError::AiNoiseSuppressionRate(sample_rate_hz));
        }

        let stream = StreamConfig::new(sample_rate_hz, 1);
        let apm = Box::new(
            AudioProcessing::builder()
                .config(build_apm_config(config))
                .capture_config(stream)
                .render_config(stream)
                .build(),
        );
        let block_len = (sample_rate_hz / 100) as usize;

        Ok(Self {
            apm,
            config,
            sample_rate_hz,
            block_len,
            ai: config.ai_noise_suppression.then(AiNoiseSuppressor::new),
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

    /// The stages this processor runs now.
    #[must_use]
    pub const fn config(&self) -> VoiceProcessingConfig {
        self.config
    }

    /// Switches stages on and off while the processor runs. Only what
    /// differs is touched, and the AI noise suppression starts from a clean
    /// state when it comes on.
    pub fn set_config(
        &mut self,
        config: VoiceProcessingConfig,
    ) -> Result<(), VoiceProcessingError> {
        if config.ai_noise_suppression && self.sample_rate_hz != AI_SAMPLE_RATE_HZ {
            return Err(VoiceProcessingError::AiNoiseSuppressionRate(
                self.sample_rate_hz,
            ));
        }
        if config == self.config {
            return Ok(());
        }
        if config.ai_noise_suppression != self.config.ai_noise_suppression {
            self.ai = config.ai_noise_suppression.then(AiNoiseSuppressor::new);
        }
        self.apm.apply_config(build_apm_config(config));
        self.config = config;
        Ok(())
    }

    /// The AI noise suppression's voice probability for the last capture
    /// block, `None` while it is off.
    #[must_use]
    pub fn voice_probability(&self) -> Option<f32> {
        self.ai.as_ref().map(|ai| ai.voice_probability)
    }

    /// Forgets what the AI noise suppression has heard: its next block
    /// starts from a clean state. For a capture that restarts, as it does on
    /// a device change; nothing when it is off.
    pub fn reset_ai_noise_suppression(&mut self) {
        if self.ai.is_some() {
            self.ai = Some(AiNoiseSuppressor::new());
        }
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

    /// Processes one 10 ms microphone block in place: the APM (its high-pass
    /// filter, echo cancellation, noise suppression and AGC2, in WebRTC's own
    /// order), then the AI noise suppression, per whichever stages
    /// [`VoiceProcessingConfig`] enabled. No allocation.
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
        // RNNoise only after the echo canceller has seen the raw signal.
        if let Some(ai) = &mut self.ai {
            ai.denoise(near_end);
        }
        Ok(())
    }

    /// What the echo canceller says of itself now; `None` before its first capture block or
    /// while it is off.
    #[must_use]
    pub fn echo_stats(&self) -> Option<EchoStats> {
        let stats = self.apm.statistics();
        Some(EchoStats {
            return_loss_db: stats.echo_return_loss? as f32,
            enhancement_db: stats.echo_return_loss_enhancement? as f32,
            delay_ms: stats.delay_ms?,
        })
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
        // AEC3's Markov model of "no echo comes back here" (a headset) decides within a second or
        // two what the older counters take six for, during which the near voice is muffled; with
        // an echo the two did the same in the echo bench (hub-audio-platform, `echo_bench`).
        echo_canceller: config.echo_cancellation.then(|| EchoCanceller {
            transparent_mode: TransparentModeType::Hmm,
            ..EchoCanceller::default()
        }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rnnoise_takes_the_blocks_this_crate_processes() {
        assert_eq!(DenoiseState::FRAME_SIZE, PROCESSING_BLOCK_SAMPLES);
    }

    /// ses-motoru-onemli: the WebRTC noise suppression runs at its configured level whether
    /// or not the AI noise suppression is on; RNNoise no longer stands in for it (it runs
    /// after the APM, never before AEC3).
    #[test]
    fn the_ai_noise_suppression_leaves_the_webrtc_level_alone() {
        let apm_level = |config: VoiceProcessingConfig| {
            build_apm_config(config)
                .noise_suppression
                .map(|suppression| suppression.level)
        };
        let moderate = VoiceProcessingConfig {
            ai_noise_suppression: false,
            noise_suppression: Some(NoiseSuppressionLevel::Moderate),
            ..VoiceProcessingConfig::default()
        };
        assert_eq!(
            apm_level(moderate),
            Some(SonoraNoiseSuppressionLevel::Moderate)
        );
        assert_eq!(
            apm_level(VoiceProcessingConfig {
                ai_noise_suppression: true,
                ..moderate
            }),
            Some(SonoraNoiseSuppressionLevel::Moderate)
        );
        assert_eq!(
            apm_level(VoiceProcessingConfig {
                noise_suppression: None,
                ai_noise_suppression: true,
                ..moderate
            }),
            None,
            "a disabled noise suppression stays disabled"
        );
    }

    #[test]
    fn the_ai_noise_suppression_needs_48_khz() {
        let config = VoiceProcessingConfig {
            ai_noise_suppression: true,
            ..VoiceProcessingConfig::default()
        };
        assert!(
            !VoiceProcessingConfig::default().ai_noise_suppression,
            "off by default"
        );
        assert_eq!(
            VoiceProcessor::new(config, 16_000, AudioChannels::Mono).err(),
            Some(VoiceProcessingError::AiNoiseSuppressionRate(16_000))
        );
        let without_ai = VoiceProcessingConfig {
            ai_noise_suppression: false,
            ..config
        };
        let mut processor = VoiceProcessor::new(without_ai, 16_000, AudioChannels::Mono).unwrap();
        assert_eq!(
            processor.set_config(config),
            Err(VoiceProcessingError::AiNoiseSuppressionRate(16_000))
        );
        assert_eq!(
            processor.config(),
            without_ai,
            "a refused config changes nothing"
        );
    }

    #[test]
    fn the_ai_noise_suppression_switches_on_and_off_while_running() {
        let off = VoiceProcessingConfig::default();
        let on = VoiceProcessingConfig {
            ai_noise_suppression: true,
            ..off
        };
        let mut processor = VoiceProcessor::new(off, 48_000, AudioChannels::Mono).unwrap();
        let mut block = vec![0.01_f32; PROCESSING_BLOCK_SAMPLES];
        processor.process_capture_10ms(&mut block).unwrap();
        assert_eq!(processor.voice_probability(), None);

        processor.set_config(on).unwrap();
        assert_eq!(processor.config(), on);
        processor.process_capture_10ms(&mut block).unwrap();
        assert!(processor.voice_probability().is_some());

        processor.set_config(off).unwrap();
        assert_eq!(processor.voice_probability(), None);
        processor.reset_ai_noise_suppression();
        assert_eq!(processor.voice_probability(), None, "nothing to reset");
    }

    /// Round-2 review question: does RNNoise after AGC2 stack its own attenuation on the WebRTC
    /// chain's? A synthetic-tone level check only, run by hand (`--ignored --nocapture`): a gated
    /// harmonic tone in white noise through the default chain with the AI noise suppression off
    /// and on; the level of the last second of each, in dBFS. The tone is not speech, so this is
    /// no evidence about speech quality or speech level: that needs real speech recordings and
    /// PESQ/ViSQOL, never this number.
    #[test]
    #[ignore = "a synthetic-tone level check, not a check of speech"]
    fn synthetic_tone_level_with_rnnoise_after_agc() {
        let run = |ai: bool| {
            let config = VoiceProcessingConfig {
                ai_noise_suppression: ai,
                ..VoiceProcessingConfig::default()
            };
            let mut processor = VoiceProcessor::new(config, 48_000, AudioChannels::Mono).unwrap();
            let mut seed = 0x1234_5678_u32;
            let mut noise = move || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
            };
            let mut energy = 0.0_f64;
            let mut count = 0_u64;
            for block_index in 0..500 {
                let mut block = vec![0.0_f32; PROCESSING_BLOCK_SAMPLES];
                for (sample_index, sample) in block.iter_mut().enumerate() {
                    let t =
                        (block_index * PROCESSING_BLOCK_SAMPLES + sample_index) as f32 / 48_000.0;
                    // A voiced 180 Hz tone with harmonics, gated 300 ms on / 200 ms off, in noise.
                    let voiced = (t % 0.5) < 0.3;
                    let tone = (0..6)
                        .map(|h| {
                            ((h + 1) as f32 * 180.0 * std::f32::consts::TAU * t).sin()
                                / (h + 1) as f32
                        })
                        .sum::<f32>();
                    *sample = if voiced { 0.08 * tone } else { 0.0 } + 0.01 * noise();
                }
                processor.process_capture_10ms(&mut block).unwrap();
                if block_index >= 400 {
                    energy += block
                        .iter()
                        .map(|s| f64::from(*s) * f64::from(*s))
                        .sum::<f64>();
                    count += block.len() as u64;
                }
            }
            10.0 * (energy / count as f64).log10()
        };
        let off = run(false);
        let on = run(true);
        println!(
            "synthetic tone (not speech), RNNoise after AGC2: off {off:.1} dBFS, on {on:.1} dBFS, diff {:.1} dB",
            on - off
        );
    }
}
