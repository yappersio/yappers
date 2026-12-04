//! The receive side's level control: WebRTC's AGC2 (adaptive digital gain with its limiter,
//! through Sonora's APM port) on each remote voice after NetEq, before the mix. A quiet or
//! far-from-the-mic speaker is brought up to a conversational level and a loud one held under
//! the limiter, as Discord's and WebRTC's own receive paths do, so nobody needs a peer volume
//! of 200 % to be heard. Nothing here is our own gain law: the adaptive controller, its speech
//! level estimator and the limiter are WebRTC's.

use sonora::config::{AdaptiveDigital, FixedDigital, GainController2, MaxProcessingRate, Pipeline};
use sonora::{AudioProcessing, StreamConfig};

use crate::{FRAME_SAMPLES_PER_CHANNEL, SAMPLE_RATE_HZ, VoiceProcessingError};

/// Samples of one 10 ms APM block at 48 kHz mono.
const BLOCK_SAMPLES: usize = FRAME_SAMPLES_PER_CHANNEL / 2;
/// The most the receive side raises a voice: 30 dB lifts a -50 dBFS whisper to speech level,
/// and caps how far line noise in a long silence can be pumped up (the controller's own
/// noise ceiling, -50 dBFS, guards that too).
const MAX_GAIN_DB: f32 = 30.0;
/// Where the adaptive gain starts before the controller has measured the voice: unity. AGC2
/// moves it only on what its voice detector takes for speech, so a higher start would lift
/// anything else -- music, a tone, a misjudged loud voice -- straight into the limiter.
const INITIAL_GAIN_DB: f32 = 0.0;
/// Makeup gain after the adaptive stage: AGC2's fixed digital gain, which turns its limiter
/// into a compressor (Sonora's own description), so speech plays as full as Discord's.
const MAKEUP_GAIN_DB: f32 = 6.0;

/// One remote voice's AGC2.
pub struct ReceiveGain {
    /// Boxed: tens of kilobytes, as the capture APM.
    apm: Box<AudioProcessing>,
    block: [i16; BLOCK_SAMPLES],
}

impl ReceiveGain {
    pub fn new() -> Self {
        let stream = StreamConfig::new(SAMPLE_RATE_HZ, 1);
        let config = sonora::Config {
            pipeline: Pipeline {
                maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
                ..Pipeline::default()
            },
            gain_controller2: Some(GainController2 {
                adaptive_digital: Some(AdaptiveDigital {
                    max_gain_db: MAX_GAIN_DB,
                    initial_gain_db: INITIAL_GAIN_DB,
                    ..AdaptiveDigital::default()
                }),
                fixed_digital: FixedDigital {
                    gain_db: MAKEUP_GAIN_DB,
                },
                ..GainController2::default()
            }),
            ..sonora::Config::default()
        };
        Self {
            apm: Box::new(
                AudioProcessing::builder()
                    .config(config)
                    .capture_config(stream)
                    .render_config(stream)
                    .build(),
            ),
            block: [0; BLOCK_SAMPLES],
        }
    }

    /// Levels one 20 ms mono frame in place, as two 10 ms blocks.
    pub fn process(&mut self, pcm: &mut [i16]) -> Result<(), VoiceProcessingError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(VoiceProcessingError::BlockLength {
                expected: FRAME_SAMPLES_PER_CHANNEL,
                actual: pcm.len(),
            });
        }
        for half in pcm.chunks_exact_mut(BLOCK_SAMPLES) {
            self.block.copy_from_slice(half);
            self.apm.process_capture_i16(&self.block, half)?;
        }
        Ok(())
    }
}

impl Default for ReceiveGain {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice-like harmonic signal at `amplitude` peak, 20 ms at a time.
    fn voice(frame: usize, amplitude: f32) -> Vec<i16> {
        (0..FRAME_SAMPLES_PER_CHANNEL)
            .map(|index| {
                let t = (frame * FRAME_SAMPLES_PER_CHANNEL + index) as f32 / 48_000.0;
                let syllable = 0.6 + 0.4 * (t * 4.0 * std::f32::consts::TAU).sin();
                let f0 = 150.0 * std::f32::consts::TAU * t;
                let wave = f0.sin() + 0.5 * (2.0 * f0).sin() + 0.25 * (3.0 * f0).sin();
                (wave * syllable * amplitude / 1.75) as i16
            })
            .collect()
    }

    fn rms_dbfs(pcm: &[i16]) -> f32 {
        let mean = pcm
            .iter()
            .map(|sample| (f32::from(*sample) / 32_768.0).powi(2))
            .sum::<f32>()
            / pcm.len() as f32;
        10.0 * mean.max(1e-12).log10()
    }

    /// Runs three seconds of the voice through, then measures one more second.
    fn level_after_settling(amplitude: f32) -> (f32, f32, i16) {
        let mut gain = ReceiveGain::new();
        let mut input = Vec::new();
        let mut output = Vec::new();
        for frame in 0..200 {
            let mut pcm = voice(frame, amplitude);
            if frame >= 150 {
                input.extend_from_slice(&pcm);
            }
            gain.process(&mut pcm).unwrap();
            if frame >= 150 {
                output.extend_from_slice(&pcm);
            }
        }
        let peak = output
            .iter()
            .map(|sample| sample.saturating_abs())
            .max()
            .unwrap();
        (rms_dbfs(&input), rms_dbfs(&output), peak)
    }

    /// AGC2 adapts only to what its RNN voice detector takes for speech, which a synthetic
    /// harmonic is not: a quiet signal still gets the initial and makeup gain, never a cut. Its gain on real
    /// speech is measured in the audio lab (`level_change_db` per clip).
    #[test]
    fn a_quiet_signal_is_never_cut() {
        let (input, output, _) = level_after_settling(1_000.0);
        assert!(
            output >= input + MAKEUP_GAIN_DB - 1.0,
            "a {input:.1} dBFS signal went down to {output:.1} dBFS"
        );
    }

    #[test]
    fn a_loud_voice_is_compressed_under_the_limiter() {
        let (input, output, _) = level_after_settling(30_000.0);
        assert!(
            output <= input + MAKEUP_GAIN_DB,
            "{input:.1} dBFS went to {output:.1}"
        );
        assert!(
            output < -1.0,
            "the limiter let the voice reach {output:.1} dBFS"
        );
    }

    #[test]
    fn a_frame_of_another_size_is_refused() {
        let mut gain = ReceiveGain::new();
        assert!(gain.process(&mut [0; 480]).is_err());
    }
}
