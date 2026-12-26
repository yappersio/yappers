//! The capture chain: what a 20 ms microphone frame goes through before it
//! is encoded, shared by a voice session and the microphone test (test
//! round 1, T17 and T27). AI noise suppression, echo cancellation, noise
//! suppression, AGC2 and the high-pass filter process it as two 10 ms blocks
//! (see [`crate::VoiceProcessor`]); the voice gate then keeps the frame or
//! replaces it by silence, and the frame's level goes to whoever shows the
//! meter.
//!
//! ## The echo reference
//!
//! A desktop's audio worker hands each capture frame over together with what
//! the speakers played meanwhile ([`EchoReference`]): both ran on the devices'
//! clocks, so neither a pause, a mute nor the playback queue's steering moves
//! one against the other. A capture without one (a phone, whose system
//! cancels the echo itself, and tools) is compared with the mix given to
//! [`CaptureChain::feed_render`]. Either way every block goes to AEC3 as it
//! comes: its own render buffer takes up jitter and drift, as it does in
//! WebRTC, and no queue here can fall behind the microphone.
//!
//! The whole system's output comes from a tap that may deliver it later than
//! the microphone hears it, and AEC3 cannot use a reference from the future.
//! So once such a reference came, the chain holds the microphone back by
//! [`CAPTURE_HOLD_SAMPLES`] for the rest of its life, as Chrome does. Should
//! AEC3 still find no delay at all between the two, the reference comes too
//! late, and the chain holds the microphone one step more, three at most.

use std::collections::VecDeque;

use crate::{
    AudioChannels, EchoReference, EchoReport, EchoStats, FRAME_SAMPLES_PER_CHANNEL,
    OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES, SAMPLE_RATE_HZ, VoiceGate, VoiceProcessingConfig,
    VoiceProcessingError, VoiceProcessor, VoiceTuning, echo::EchoMeter, frame_level,
    pcm16_to_float,
};

/// Most 10 ms blocks of the mix that wait for the next capture frame, 160 ms.
const RENDER_FIFO_BLOCKS: usize = 16;
/// How long the microphone is held back once the system's output is the reference, 20 ms.
pub const CAPTURE_HOLD_SAMPLES: usize = FRAME_SAMPLES_PER_CHANNEL;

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
    hold: CaptureHold,
    meter: EchoMeter,
    gate: VoiceGate,
    gate_sensitivity: u8,
}

/// Most steps of [`CAPTURE_HOLD_SAMPLES`] the microphone is held back.
const MAX_HOLD_STEPS: usize = 3;
/// How long AEC3 finds no delay behind a sounding reference of the system before the microphone
/// is held one step more, 3 s.
const LATE_REFERENCE_FRAMES: u32 = 150;

/// Holds the microphone back, going over to a longer hold in a crossfade, so the voice has
/// neither a gap nor a step.
struct CaptureHold {
    /// The last frames, the newest first.
    past: [[i16; CAPTURE_HOLD_SAMPLES]; MAX_HOLD_STEPS],
    steps: usize,
    /// Sounding frames of the system's reference in a row with no delay found.
    late: u32,
}

impl CaptureHold {
    const fn new() -> Self {
        Self {
            past: [[0; CAPTURE_HOLD_SAMPLES]; MAX_HOLD_STEPS],
            steps: 0,
            late: 0,
        }
    }

    /// The frame to process for `pcm`: itself or, held, an earlier one. `system`: the reference
    /// is the system's output.
    fn pass(&mut self, pcm: &[i16], system: bool) -> [i16; FRAME_SAMPLES_PER_CHANNEL] {
        let mut newest = [0_i16; FRAME_SAMPLES_PER_CHANNEL];
        newest.copy_from_slice(pcm);
        let mut out = match self.steps {
            0 => newest,
            steps => self.past[steps - 1],
        };
        let more = (system && self.steps == 0) || self.late >= LATE_REFERENCE_FRAMES;
        if more && self.steps < MAX_HOLD_STEPS {
            for (index, (out, &past)) in out.iter_mut().zip(&self.past[self.steps]).enumerate() {
                let weight = (index + 1) as f32 / FRAME_SAMPLES_PER_CHANNEL as f32;
                *out = (f32::from(*out) * (1.0 - weight) + f32::from(past) * weight) as i16;
            }
            self.steps += 1;
            self.late = 0;
        }
        self.past.rotate_right(1);
        self.past[0] = newest;
        out
    }

    /// Hears of a frame the canceller did against a sounding reference of the system.
    fn observe(&mut self, stats: Option<EchoStats>) {
        self.late = match stats {
            Some(stats) if stats.delay_ms <= 0 => self.late.saturating_add(1),
            _ => 0,
        };
    }
}

impl CaptureChain {
    /// A chain running `config`'s stages with the voice gate wide open.
    pub fn new(config: VoiceProcessingConfig) -> Result<Self, VoiceProcessingError> {
        Ok(Self {
            processor: VoiceProcessor::new(config, SAMPLE_RATE_HZ, AudioChannels::Mono)?,
            assembler: OpusFrameAssembler::new(),
            render_fifo: VecDeque::with_capacity(RENDER_FIFO_BLOCKS),
            hold: CaptureHold::new(),
            meter: EchoMeter::default(),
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
    /// canceller's far-end reference for the next capture frame that brings
    /// none of its own. Give it every tick, a silent one as silence: the
    /// speakers play that too. Anything but one 20 ms frame is ignored: a
    /// malformed mix is a playback problem, not a capture one.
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

    /// [`Self::process_with_reference`] against the mix fed so far.
    pub fn process(
        &mut self,
        pcm: &[i16],
        discontinuous: bool,
    ) -> Result<ProcessedCapture, VoiceProcessingError> {
        self.process_with_reference(pcm, None, discontinuous)
    }

    /// Processes one 20 ms capture frame as its two 10 ms blocks, among them
    /// the far-end blocks of `reference`, or, without one, of the mix fed
    /// since the last frame.
    /// `discontinuous` marks a frame that does not follow the one before it
    /// -- the first after a device change, a mute or dropped capture --
    /// and the AI noise suppression forgets what it heard.
    pub fn process_with_reference(
        &mut self,
        pcm: &[i16],
        reference: Option<&EchoReference>,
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
        }
        if discontinuous || reference.is_some() {
            // The mix played on through the pause; what queued up meanwhile has no capture.
            self.render_fifo.clear();
        }
        let system = reference.is_some_and(EchoReference::is_system);
        if let Some(reference) = reference {
            self.meter.drop_blocks(reference.dropped());
        }
        let mut blocks = reference.map(EchoReference::blocks);
        let mut waiting = blocks
            .as_ref()
            .map_or(self.render_fifo.len(), ExactSizeIterator::len);
        self.meter
            .miss_blocks(2_u32.saturating_sub(u32::try_from(waiting).unwrap_or(2)));
        let held = self.hold.pass(pcm, system);
        let mut reference_squares = 0.0_f32;
        let mut frame = None;
        let mut sum_of_squares = 0.0_f32;
        let mut voice_probability: Option<f32> = None;
        for (index, half) in held.chunks_exact(PROCESSING_BLOCK_SAMPLES).enumerate() {
            // Spread over the frame's two halves, so AEC3 sees as even a feed as there is.
            let feed = waiting.div_ceil(2 - index);
            waiting -= feed;
            for _ in 0..feed {
                let render = match &mut blocks {
                    Some(blocks) => blocks.next().map(to_float_block),
                    None => self.render_fifo.pop_front(),
                };
                let Some(render) = render else { break };
                reference_squares += render.iter().map(|sample| sample * sample).sum::<f32>()
                    / PROCESSING_BLOCK_SAMPLES as f32;
                self.processor.process_render_10ms(&render)?;
            }
            let mut block = to_float_block(half);
            self.processor.process_capture_10ms(&mut block)?;
            sum_of_squares += block.iter().map(|sample| sample * sample).sum::<f32>();
            if let Some(probability) = self.processor.voice_probability() {
                voice_probability =
                    Some(voice_probability.map_or(probability, |seen| seen.max(probability)));
            }
            frame = self.assembler.push_block(&block)?;
        }
        let mean_square = sum_of_squares / FRAME_SAMPLES_PER_CHANNEL as f32;
        let stats = self.processor.echo_stats();
        if system && EchoMeter::sounds(reference_squares) {
            self.hold.observe(stats);
        }
        self.meter.frame(
            reference_squares,
            system,
            held.iter()
                .map(|&sample| pcm16_to_float(sample).powi(2))
                .sum::<f32>()
                / FRAME_SAMPLES_PER_CHANNEL as f32,
            mean_square,
            stats,
        );
        let level = frame_level(mean_square);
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

    /// How the echo canceller did since the last report, for the call's log; `None` when no
    /// frame came since.
    pub fn take_echo_report(&mut self) -> Option<EchoReport> {
        self.meter.take()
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
