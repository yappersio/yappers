//! Sums the decoded 20 ms frames of every remote sender into one playback
//! frame, which is also the echo canceller's far-end reference.

use crate::{FRAME_SAMPLES_PER_CHANNEL, VoiceMediaError};

/// Largest absolute sample the mixer's limiter lets through, about -0.9 dBFS,
/// so a loud crowd is turned down instead of clipping.
pub const MAX_MIX_SAMPLE: i16 = 29_491;
/// How far the limiter's gain may recover toward unity per 20 ms frame: from
/// its deepest cut back to unity in about 400 ms.
const GAIN_RELEASE_PER_FRAME: f32 = 0.05;

/// Mixes the receivers' frames with a peak limiter. The gain drops within
/// the frame, before the first sample that would exceed [`MAX_MIX_SAMPLE`],
/// and recovers gradually, so the mix never clips and does not pump from
/// frame to frame.
pub struct VoiceMixer {
    gain: f32,
    sum: Vec<i32>,
}

impl VoiceMixer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            gain: 1.0,
            sum: vec![0; FRAME_SAMPLES_PER_CHANNEL],
        }
    }

    /// Mixes one 20 ms frame per contributing sender into one playback
    /// frame, or returns `None` when no sender contributed.
    pub fn mix<'a>(
        &mut self,
        frames: impl IntoIterator<Item = &'a [i16]>,
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        self.sum.fill(0);
        let mut contributors = 0_usize;
        for frame in frames {
            if frame.len() != FRAME_SAMPLES_PER_CHANNEL {
                return Err(VoiceMediaError::MixFrameSize(frame.len()));
            }
            for (total, sample) in self.sum.iter_mut().zip(frame) {
                *total = total.saturating_add(i32::from(*sample));
            }
            contributors += 1;
        }
        if contributors == 0 {
            return Ok(None);
        }

        let limit = f32::from(MAX_MIX_SAMPLE);
        let peak = self
            .sum
            .iter()
            .map(|total| total.unsigned_abs())
            .max()
            .unwrap_or(0);
        let target = if peak > u32::from(MAX_MIX_SAMPLE.unsigned_abs()) {
            limit / peak as f32
        } else {
            1.0
        };
        let start = self.gain;
        let end = if target <= start {
            target
        } else {
            (start + GAIN_RELEASE_PER_FRAME).min(target)
        };
        // A falling gain ramps down before the first sample that needs it,
        // so the frame starts where the last one ended and every sample stays
        // within the limit; a rising one ramps across the frame and never
        // passes this frame's target.
        let ramp_samples = if end < start {
            self.sum
                .iter()
                .position(|total| total.unsigned_abs() as f32 * start > limit)
                .unwrap_or(FRAME_SAMPLES_PER_CHANNEL)
        } else {
            FRAME_SAMPLES_PER_CHANNEL
        };
        let step = (end - start) / ramp_samples.max(1) as f32;
        let pcm = self
            .sum
            .iter()
            .enumerate()
            .map(|(index, total)| {
                let gain = if index < ramp_samples {
                    start + step * (index + 1) as f32
                } else {
                    end
                };
                (*total as f32 * gain).round().clamp(-limit, limit) as i16
            })
            .collect();
        self.gain = end;
        Ok(Some(pcm))
    }
}

impl Default for VoiceMixer {
    fn default() -> Self {
        Self::new()
    }
}
