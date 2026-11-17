//! The voice gate (test round 1, T17 and T27): decides, for every 20 ms
//! capture frame after the chain processed it, whether it is voice worth
//! sending. A frame the gate holds back is replaced by silence, which the
//! Opus encoder's discontinuous transmission then leaves unsent, so a quiet
//! room, a fan or a keyboard costs no bandwidth.
//!
//! A frame passes when it is at least as loud as the user's sensitivity says
//! and, while the AI noise suppression runs, when its voice probability says
//! it is a voice. Speech has gaps, so once a frame passed the gate stays open
//! for [`GATE_HOLD_FRAMES`] more, and a word's tail is never cut. Both edges
//! are ramped ([`GATE_ATTACK_SAMPLES`], [`GATE_RELEASE_SAMPLES`]): a frame
//! replaced by silence while the waveform still moves clicks at the receiver.

use crate::FRAME_SAMPLES_PER_CHANNEL;

/// The quietest level the meter and the gate tell apart, in dB below full
/// scale: anything softer reads as `0.0`.
const LEVEL_FLOOR_DB: f32 = -60.0;
/// Frames the gate stays open after the last one that passed: 240 ms.
pub const GATE_HOLD_FRAMES: u32 = 12;
/// Samples over which an opening gate reaches full gain, 5 ms at 48 kHz:
/// short enough to keep a word's onset, long enough that the rise is no click.
pub const GATE_ATTACK_SAMPLES: usize = 240;
/// Samples over which a closing gate fades out, 100 ms at 48 kHz: the tail
/// still leaves after the hold ends, and the waveform reaches silence in steps
/// too small to hear.
pub const GATE_RELEASE_SAMPLES: usize = 4_800;
/// Lowest voice probability of the AI noise suppression that still counts as
/// a voice. RNNoise answers close to `1.0` for speech and close to `0.0` for
/// noise; the bar is low because a fricative or a whisper scores low too and
/// the hold covers the words' gaps.
pub(crate) const MIN_VOICE_PROBABILITY: f32 = 0.3;

/// The level of a frame with the given mean square, on the meter's scale:
/// `0.0` at [`LEVEL_FLOOR_DB`] and below, `1.0` at full scale, linear in dB
/// between. `mean_square` is over samples in `-1.0..=1.0`.
#[must_use]
pub fn frame_level(mean_square: f32) -> f32 {
    if mean_square.is_nan() || mean_square <= 0.0 {
        return 0.0;
    }
    let db = 10.0 * mean_square.log10();
    ((db - LEVEL_FLOOR_DB) / -LEVEL_FLOOR_DB).clamp(0.0, 1.0)
}

/// The gate itself (see the module doc).
#[derive(Clone, Copy, Debug)]
pub struct VoiceGate {
    threshold: f32,
    hold: u32,
    /// The gain the last frame left off at, from 0 (silence) to 1 (open).
    gain: f32,
}

impl VoiceGate {
    /// A closed gate at `sensitivity` percent of the meter's scale.
    #[must_use]
    pub fn new(sensitivity: u8) -> Self {
        Self {
            threshold: threshold_of(sensitivity),
            hold: 0,
            gain: 0.0,
        }
    }

    /// Moves the threshold; the hold that runs stays.
    pub fn set_sensitivity(&mut self, sensitivity: u8) {
        self.threshold = threshold_of(sensitivity);
    }

    /// Whether the frame of this `level` passes; `voice_probability` is the
    /// AI noise suppression's, `None` while it is off.
    pub fn admit(&mut self, level: f32, voice_probability: Option<f32>) -> bool {
        let loud_enough = level >= self.threshold;
        let voiced =
            voice_probability.is_none_or(|probability| probability >= MIN_VOICE_PROBABILITY);
        if loud_enough && voiced {
            self.hold = GATE_HOLD_FRAMES;
            return true;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return true;
        }
        false
    }

    /// Applies the gate's gain envelope to one frame: an opening gate rises
    /// over [`GATE_ATTACK_SAMPLES`], an open one passes the frame unchanged,
    /// and a gate that just closed falls over [`GATE_RELEASE_SAMPLES`], so the
    /// frame's edge never steps the waveform.
    pub fn envelope(&mut self, pcm: &mut [i16; FRAME_SAMPLES_PER_CHANNEL], open: bool) {
        let target = if open { 1.0 } else { 0.0 };
        if self.gain == target {
            if target == 0.0 {
                pcm.fill(0);
            }
            return;
        }
        let step = if target > self.gain {
            1.0 / GATE_ATTACK_SAMPLES as f32
        } else {
            1.0 / GATE_RELEASE_SAMPLES as f32
        };
        for sample in pcm.iter_mut() {
            if target > self.gain {
                self.gain = (self.gain + step).min(target);
            } else {
                self.gain = (self.gain - step).max(target);
            }
            *sample = (f32::from(*sample) * self.gain).round() as i16;
        }
    }
}

fn threshold_of(sensitivity: u8) -> f32 {
    f32::from(sensitivity.min(crate::MAX_GATE_SENSITIVITY)) / f32::from(crate::MAX_GATE_SENSITIVITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_scale_runs_from_silence_to_full_scale() {
        assert_eq!(frame_level(0.0), 0.0);
        assert_eq!(frame_level(f32::NAN), 0.0);
        assert_eq!(frame_level(1.0e-9), 0.0, "-90 dB is below the floor");
        assert!((frame_level(1.0) - 1.0).abs() < 1.0e-6);
        assert_eq!(frame_level(4.0), 1.0, "beyond full scale is held to it");
        // -30 dB is the middle of the scale.
        assert!((frame_level(1.0e-3) - 0.5).abs() < 1.0e-4);
    }

    #[test]
    fn a_wide_open_gate_passes_every_level_but_closes_on_noise() {
        let mut gate = VoiceGate::new(0);
        assert!(gate.admit(0.0, None), "sensitivity 0 lets silence through");
        assert!(gate.admit(0.01, None));

        let mut gate = VoiceGate::new(0);
        assert!(!gate.admit(0.9, Some(0.05)), "loud noise is not a voice");
    }

    #[test]
    fn the_threshold_holds_back_quieter_frames() {
        let mut gate = VoiceGate::new(40);
        assert!(!gate.admit(0.39, None));
        assert!(gate.admit(0.4, None));
        gate.set_sensitivity(80);
        // The hold of the frame that passed still runs.
        assert!(gate.admit(0.5, None));
    }

    #[test]
    fn a_voice_keeps_the_gate_open_through_its_gaps_and_no_longer() {
        let mut gate = VoiceGate::new(50);
        assert!(gate.admit(0.8, Some(0.9)));
        for frame in 0..GATE_HOLD_FRAMES {
            assert!(gate.admit(0.1, Some(0.02)), "hold frame {frame}");
        }
        assert!(!gate.admit(0.1, Some(0.02)), "the hold is over");
        assert!(gate.admit(0.8, Some(0.9)), "the next word opens it again");
    }

    #[test]
    fn a_closed_gate_stays_closed_on_silence() {
        let mut gate = VoiceGate::new(10);
        for _ in 0..100 {
            assert!(!gate.admit(0.0, Some(0.0)));
        }
    }
}
