//! The capture chain's settings that change while a voice session or a
//! microphone test runs (test round 1, T17 and T27): whether the AI noise
//! suppression is on and how sensitive the voice gate is. Whoever owns the
//! settings writes a [`SharedTuning`]; whoever runs the chain reads it once
//! per frame and retunes the chain only when the value moved.

use std::sync::atomic::{AtomicU32, Ordering};

/// Highest gate sensitivity: a percentage of the level meter's range, whose
/// far end is a full-scale signal (see [`crate::frame_level`]).
pub const MAX_GATE_SENSITIVITY: u8 = 100;

/// How the capture chain is tuned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceTuning {
    /// RNNoise removes the noise ahead of the rest of the chain, whose own
    /// noise suppression drops to its lowest level meanwhile.
    pub ai_noise_suppression: bool,
    /// The quietest level the voice gate lets through, `0..=`
    /// [`MAX_GATE_SENSITIVITY`] on the level meter's scale. `0` lets every
    /// level through, so only the voice probability of the AI noise
    /// suppression closes the gate.
    pub gate_sensitivity: u8,
}

impl Default for VoiceTuning {
    /// The AI noise suppression is off by default: WebRTC's own noise suppression runs, and the AI
    /// one stays an opt-in (it costs latency and dulls quiet voices; measured 2026-12-02).
    fn default() -> Self {
        Self {
            ai_noise_suppression: false,
            gate_sensitivity: 0,
        }
    }
}

impl VoiceTuning {
    /// This tuning with a sensitivity held to [`MAX_GATE_SENSITIVITY`].
    #[must_use]
    pub const fn clamped(self) -> Self {
        Self {
            ai_noise_suppression: self.ai_noise_suppression,
            gate_sensitivity: if self.gate_sensitivity > MAX_GATE_SENSITIVITY {
                MAX_GATE_SENSITIVITY
            } else {
                self.gate_sensitivity
            },
        }
    }

    const fn pack(self) -> u32 {
        let tuning = self.clamped();
        (tuning.ai_noise_suppression as u32) | ((tuning.gate_sensitivity as u32) << 8)
    }

    const fn unpack(bits: u32) -> Self {
        Self {
            ai_noise_suppression: bits & 1 == 1,
            gate_sensitivity: ((bits >> 8) & 0xff) as u8,
        }
        .clamped()
    }
}

/// A [`VoiceTuning`] one thread sets and another reads, without a lock.
#[derive(Debug)]
pub struct SharedTuning(AtomicU32);

impl SharedTuning {
    #[must_use]
    pub const fn new(tuning: VoiceTuning) -> Self {
        Self(AtomicU32::new(tuning.pack()))
    }

    #[must_use]
    pub fn get(&self) -> VoiceTuning {
        VoiceTuning::unpack(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, tuning: VoiceTuning) {
        self.0.store(tuning.pack(), Ordering::Release);
    }
}

impl Default for SharedTuning {
    fn default() -> Self {
        Self::new(VoiceTuning::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_tuning_is_ai_off_with_the_gate_wide_open() {
        assert_eq!(
            VoiceTuning::default(),
            VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 0,
            }
        );
        assert_eq!(SharedTuning::default().get(), VoiceTuning::default());
    }

    #[test]
    fn a_shared_tuning_reads_back_what_was_set() {
        let shared = SharedTuning::default();
        for tuning in [
            VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 37,
            },
            VoiceTuning {
                ai_noise_suppression: true,
                gate_sensitivity: MAX_GATE_SENSITIVITY,
            },
            VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 0,
            },
        ] {
            shared.set(tuning);
            assert_eq!(shared.get(), tuning);
        }
    }

    #[test]
    fn a_sensitivity_beyond_the_range_is_held_to_it() {
        let shared = SharedTuning::default();
        shared.set(VoiceTuning {
            ai_noise_suppression: false,
            gate_sensitivity: 250,
        });
        assert_eq!(shared.get().gate_sensitivity, MAX_GATE_SENSITIVITY);
        assert!(!shared.get().ai_noise_suppression);
    }
}
