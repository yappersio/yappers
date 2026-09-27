use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use cpal::{FromSample, Sample};

const CALLBACK_RING_SAMPLES: usize = 9_600;

#[derive(Debug)]
pub(super) struct CallbackRing {
    samples: Mutex<VecDeque<f32>>,
    dropped: AtomicU64,
    missing: AtomicU64,
    contention: AtomicU64,
}

impl CallbackRing {
    pub(super) fn new() -> Self {
        Self {
            samples: Mutex::new(VecDeque::with_capacity(CALLBACK_RING_SAMPLES)),
            dropped: AtomicU64::new(0),
            missing: AtomicU64::new(0),
            contention: AtomicU64::new(0),
        }
    }

    /// Downmixes one device callback's interleaved frames to mono `f32` and
    /// pushes them, converting from `T` first. `T` is `f32` on WASAPI and
    /// CoreAudio, and `f32` or `i16` on ALSA (see `streams::select_stream_config`).
    pub(super) fn try_push_interleaved_mono<T>(&self, samples: &[T], channels: usize)
    where
        T: Sample,
        f32: FromSample<T>,
    {
        let Ok(mut queue) = self.samples.try_lock() else {
            self.contention.fetch_add(
                u64::try_from(samples.len() / channels.max(1)).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
            return;
        };
        if channels == 0 {
            return;
        }
        for frame in samples.chunks_exact(channels) {
            let mono = frame
                .iter()
                .map(|&sample| f32::from_sample(sample))
                .sum::<f32>()
                / channels as f32;
            push_sample(&mut queue, mono, &self.dropped);
        }
    }

    /// Fills one device callback's interleaved output frames from the mono
    /// `f32` queue, converting to `T` (see [`Self::try_push_interleaved_mono`]
    /// for which `T` a device callback uses).
    pub(super) fn try_fill_interleaved<T>(&self, output: &mut [T], channels: usize)
    where
        T: Sample + FromSample<f32>,
    {
        let Ok(mut queue) = self.samples.try_lock() else {
            output.fill(T::EQUILIBRIUM);
            self.contention.fetch_add(
                u64::try_from(output.len() / channels.max(1)).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
            return;
        };
        if channels == 0 {
            output.fill(T::EQUILIBRIUM);
            return;
        }
        for frame in output.chunks_exact_mut(channels) {
            let sample = queue.pop_front().unwrap_or_else(|| {
                self.missing.fetch_add(1, Ordering::Relaxed);
                0.0
            });
            frame.fill(T::from_sample(sample));
        }
        let remainder = output.len() % channels;
        if remainder != 0 {
            let remainder_start = output.len() - remainder;
            output[remainder_start..].fill(T::EQUILIBRIUM);
        }
    }

    pub(super) fn push(&self, samples: &[f32]) -> usize {
        let Ok(mut queue) = self.samples.lock() else {
            return samples.len();
        };
        let before = self.dropped.load(Ordering::Relaxed);
        for sample in samples {
            push_sample(&mut queue, *sample, &self.dropped);
        }
        usize::try_from(self.dropped.load(Ordering::Relaxed).saturating_sub(before))
            .unwrap_or(usize::MAX)
    }

    pub(super) fn drain(&self, max_samples: usize) -> Vec<f32> {
        let Ok(mut queue) = self.samples.lock() else {
            return Vec::new();
        };
        let count = max_samples.min(queue.len());
        queue.drain(..count).collect()
    }

    pub(super) fn report(&self) -> CallbackRingReport {
        CallbackRingReport {
            dropped: self.dropped.load(Ordering::Relaxed),
            missing: self.missing.load(Ordering::Relaxed),
            contention: self.contention.load(Ordering::Relaxed),
        }
    }
}

fn push_sample(queue: &mut VecDeque<f32>, sample: f32, dropped: &AtomicU64) {
    if queue.len() == CALLBACK_RING_SAMPLES {
        queue.pop_front();
        dropped.fetch_add(1, Ordering::Relaxed);
    }
    queue.push_back(sample.clamp(-1.0, 1.0));
}

#[derive(Clone, Copy)]
pub(super) struct CallbackRingReport {
    pub(super) dropped: u64,
    pub(super) missing: u64,
    pub(super) contention: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_ring_keeps_newest_capture_samples() {
        let ring = CallbackRing::new();
        ring.push(&vec![0.1; CALLBACK_RING_SAMPLES]);
        ring.push(&[0.8, 0.9]);
        let samples = ring.drain(CALLBACK_RING_SAMPLES);
        assert_eq!(samples.len(), CALLBACK_RING_SAMPLES);
        assert_eq!(&samples[samples.len() - 2..], &[0.8, 0.9]);
        assert_eq!(ring.report().dropped, 2);
    }

    #[test]
    fn callback_output_duplicates_mono_and_zero_fills_underflow() {
        let ring = CallbackRing::new();
        ring.push(&[0.25, -0.5]);
        let mut output: [f32; 6] = [1.0; 6];
        ring.try_fill_interleaved(&mut output, 2);
        assert_eq!(output, [0.25, 0.25, -0.5, -0.5, 0.0, 0.0]);
        assert_eq!(ring.report().missing, 1);
    }

    #[test]
    fn interleaved_capture_downmixes_without_growth() {
        let ring = CallbackRing::new();
        let samples: [f32; 4] = [1.0, -1.0, 0.5, 0.25];
        ring.try_push_interleaved_mono(&samples, 2);
        assert_eq!(ring.drain(4), vec![0.0, 0.375]);
    }

    #[test]
    fn interleaved_capture_downmixes_i16_like_alsa_hardware() {
        // Plain ALSA hardware devices (no PipeWire/dmix in the way) commonly
        // offer only I16 (plan slice V7); the ring must downmix that the same
        // way it downmixes F32. Values are exact negative powers of two so
        // the i16<->f32 conversion has no rounding to account for.
        let ring = CallbackRing::new();
        let samples: [i16; 4] = [16_384, -16_384, 8_192, 4_096];
        ring.try_push_interleaved_mono(&samples, 2);
        assert_eq!(ring.drain(2), vec![0.0, 0.1875]);
    }

    #[test]
    fn callback_output_converts_to_i16_like_alsa_hardware() {
        let ring = CallbackRing::new();
        ring.push(&[0.25, -0.5]);
        let mut output: [i16; 6] = [1; 6];
        ring.try_fill_interleaved(&mut output, 2);
        assert_eq!(output, [8_192, 8_192, -16_384, -16_384, 0, 0]);
        assert_eq!(ring.report().missing, 1);
    }
}
