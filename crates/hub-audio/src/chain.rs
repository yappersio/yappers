//! The capture chain: what a 20 ms microphone frame goes through before it
//! is encoded, shared by a voice session and the microphone test (test
//! round 1, T17 and T27). AI noise suppression, echo cancellation, noise
//! suppression, AGC2 and the high-pass filter process it as two 10 ms blocks
//! (see [`crate::VoiceProcessor`]), each after its far-end reference block;
//! the voice gate then keeps the frame or replaces it by silence, and the
//! frame's level goes to whoever shows the meter.

use std::collections::VecDeque;

use crate::{
    AudioChannels, FRAME_SAMPLES_PER_CHANNEL, OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES,
    SAMPLE_RATE_HZ, VoiceGate, VoiceProcessingConfig, VoiceProcessingError, VoiceProcessor,
    VoiceTuning, frame_level, pcm16_to_float,
};

/// Pending 10 ms far-end reference blocks the echo canceller may lag behind
/// playout by, 160 ms.
const RENDER_FIFO_BLOCKS: usize = 16;

/// One processed 20 ms capture frame.
#[derive(Clone, Debug)]
pub struct ProcessedCapture {
    /// The frame to encode: the processed capture, or silence while the
    /// voice gate holds it back.
    pub pcm: [i16; FRAME_SAMPLES_PER_CHANNEL],
    /// How loud the processed capture was, before the gate (see
    /// [`crate::frame_level`]).
    pub level: f32,
    /// The voice gate let the frame through.
    pub open: bool,
    /// Speech observed by DSP for this frame, independent of encoded packet continuity.
    pub speech: bool,
}

/// The capture chain (see the module doc).
pub struct CaptureChain {
    processor: VoiceProcessor,
    assembler: OpusFrameAssembler,
    render_fifo: VecDeque<[f32; PROCESSING_BLOCK_SAMPLES]>,
    gate: VoiceGate,
    gate_sensitivity: u8,
}

impl CaptureChain {
    /// A chain running `config`'s stages with the voice gate wide open.
    pub fn new(config: VoiceProcessingConfig) -> Result<Self, VoiceProcessingError> {
        Ok(Self {
            processor: VoiceProcessor::new(config, SAMPLE_RATE_HZ, AudioChannels::Mono)?,
            assembler: OpusFrameAssembler::new(),
            render_fifo: VecDeque::with_capacity(RENDER_FIFO_BLOCKS),
            gate: VoiceGate::new(0),
            gate_sensitivity: 0,
        })
    }

    /// How the chain is tuned now.
    #[must_use]
    pub const fn tuning(&self) -> VoiceTuning {
        VoiceTuning {
            ai_noise_suppression: self.processor.config().ai_noise_suppression,
            gate_sensitivity: self.gate_sensitivity,
        }
    }

    /// Retunes the chain while it runs; nothing changes that already is as
    /// asked.
    pub fn set_tuning(&mut self, tuning: VoiceTuning) -> Result<(), VoiceProcessingError> {
        let tuning = tuning.clamped();
        self.processor.set_config(VoiceProcessingConfig {
            ai_noise_suppression: tuning.ai_noise_suppression,
            ..self.processor.config()
        })?;
        self.gate.set_sensitivity(tuning.gate_sensitivity);
        self.gate_sensitivity = tuning.gate_sensitivity;
        Ok(())
    }

    /// Queues the playback mix about to reach the speaker as the echo
    /// canceller's far-end reference for the next capture frames. Anything
    /// but one 20 ms frame is ignored: a malformed mix is a playback
    /// problem, not a capture one.
    pub fn feed_render(&mut self, pcm: &[i16]) {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return;
        }
        for half in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            if self.render_fifo.len() == RENDER_FIFO_BLOCKS {
                self.render_fifo.pop_front();
            }
            self.render_fifo.push_back(to_float_block(half));
        }
    }

    /// Processes one 20 ms capture frame as its two 10 ms blocks, each after
    /// its far-end reference block (silence when playback queued none).
    /// `discontinuous` marks a frame that does not follow the one before it
    /// -- the first after a device change, a mute or dropped capture --
    /// and the AI noise suppression forgets what it heard.
    pub fn process(
        &mut self,
        pcm: &[i16],
        discontinuous: bool,
    ) -> Result<ProcessedCapture, VoiceProcessingError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(VoiceProcessingError::BlockLength {
                expected: FRAME_SAMPLES_PER_CHANNEL,
                actual: pcm.len(),
            });
        }
        if discontinuous {
            self.processor.reset_ai_noise_suppression();
            // Playback went on through the pause: what queued up meanwhile would leave the echo
            // reference up to 160 ms behind for the rest of the call.
            self.render_fifo.clear();
        }
        let mut frame = None;
        let mut sum_of_squares = 0.0_f32;
        let mut voice_probability: Option<f32> = None;
        for half in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            let render = self
                .render_fifo
                .pop_front()
                .unwrap_or([0.0; PROCESSING_BLOCK_SAMPLES]);
            let mut block = to_float_block(half);
            self.processor.process_render_10ms(&render)?;
            self.processor.process_capture_10ms(&mut block)?;
            sum_of_squares += block.iter().map(|sample| sample * sample).sum::<f32>();
            if let Some(probability) = self.processor.voice_probability() {
                voice_probability =
                    Some(voice_probability.map_or(probability, |seen| seen.max(probability)));
            }
            frame = self.assembler.push_block(&block)?;
        }
        let level = frame_level(sum_of_squares / FRAME_SAMPLES_PER_CHANNEL as f32);
        let open = self.gate.admit(level);
        let mut pcm = frame.unwrap_or([0; FRAME_SAMPLES_PER_CHANNEL]);
        self.gate.envelope(&mut pcm, open);
        let speech = capture_speech(level, open, voice_probability);
        Ok(ProcessedCapture {
            pcm,
            level,
            open,
            speech,
        })
    }
}

fn to_float_block(pcm: &[i16]) -> [f32; PROCESSING_BLOCK_SAMPLES] {
    let mut block = [0.0_f32; PROCESSING_BLOCK_SAMPLES];
    for (dest, &sample) in block.iter_mut().zip(pcm) {
        *dest = pcm16_to_float(sample);
    }
    block
}

// AI probability ignores the gate's trailing hold. Without AI, positive processed audio
// through the user's gate is the fallback; exact silence never counts even with gate zero.
fn capture_speech(level: f32, open: bool, probability: Option<f32>) -> bool {
    open && level.is_finite()
        && level > 0.0
        && probability.is_none_or(|p| p >= crate::gate::MIN_VOICE_PROBABILITY)
}

#[cfg(test)]
mod speech_activity_tests {
    use super::capture_speech;
    #[test]
    fn zero_frames_never_count_even_with_open_gate_or_continuous_packets() {
        for _ in 0..1000 {
            assert!(!capture_speech(0.0, true, None));
            assert!(!capture_speech(0.0, true, Some(0.9)));
        }
        assert!(
            !capture_speech(0.8, true, Some(0.1)),
            "noise during gate hold is not speech"
        );
        assert!(!capture_speech(0.8, false, Some(0.9)));
    }
    #[test]
    fn actual_default_capture_chain_never_counts_subfloor_dither_as_speech() {
        let mut chain = super::CaptureChain::new(crate::VoiceProcessingConfig::default()).unwrap();
        chain.set_tuning(crate::VoiceTuning::default()).unwrap();
        let mut noise = 0x9e37_79b9_u32;
        let mut pcm = [0_i16; crate::FRAME_SAMPLES_PER_CHANNEL];
        // Magnitudes 4..6 PCM16 have approximately -76dB RMS, below the existing
        // -60dB input floor. Keep default RNNoise + AGC active, including warmup.
        for tick in 0..600 {
            for sample in &mut pcm {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                let magnitude = 4 + (noise % 3) as i16;
                *sample = if noise & 0x8000_0000 == 0 {
                    magnitude
                } else {
                    -magnitude
                };
            }
            let frame = chain.process(&pcm, tick == 0).unwrap();
            if tick >= 200 {
                assert!(
                    !frame.speech,
                    "subfloor dither became speech after DSP warmup at frame {tick}"
                );
            }
        }
    }

    #[test]
    fn positive_speech_uses_dsp_probability_and_non_ai_gate_fallback() {
        assert!(capture_speech(0.6, true, Some(0.3)));
        assert!(capture_speech(0.6, true, None));
        assert!(!capture_speech(f32::NAN, true, None));
    }
}
