use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    thread::Thread,
};

use cpal::{FromSample, Sample};

/// Per-sample step of the output's fade back in after the queue ran dry:
/// 64 samples, about 1.3 ms at 48 kHz. A power of two, so the steps sum to
/// exactly one.
const FADE_IN_STEP: f32 = 1.0 / 64.0;
/// Per-sample decay of the last value played while the queue is dry: the
/// output trails off to -25 dB within about 100 samples instead of dropping
/// to silence at once.
const UNDERRUN_DECAY: f32 = 0.97;

/// A lock-free queue of mono `f32` samples between a device callback and the
/// audio worker, one side pushing and the other popping. Neither side waits
/// for the other, so a worker the scheduler preempts can never make the
/// realtime callback drop captured samples or play a gap.
///
/// Only one thread pushes and only one pops at a time: the input callback
/// pushes capture and the worker drains it; the worker pushes playback and
/// the output callback plays it. A full queue refuses what does not fit and
/// counts it as dropped.
///
/// The output side never steps: when the queue runs dry, the last value
/// played decays toward silence, and once samples return they fade in over
/// that decaying value.
#[derive(Debug)]
pub(super) struct CallbackRing {
    slots: Box<[AtomicU32]>,
    /// Samples ever popped; only the popping side advances it.
    head: AtomicUsize,
    /// Samples ever pushed; only the pushing side advances it.
    tail: AtomicUsize,
    dropped: AtomicU64,
    missing: AtomicU64,
    /// The output side's value decaying through an underrun, as `f32` bits.
    hold: AtomicU32,
    /// The output side's fade-in gain, as `f32` bits: zero after an
    /// underrun, one while the queue keeps up.
    gain: AtomicU32,
    /// The thread a device callback's capture push wakes (the audio worker), set once.
    waker: OnceLock<Thread>,
}

impl CallbackRing {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity.max(1)).map(|_| AtomicU32::new(0)).collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
            missing: AtomicU64::new(0),
            hold: AtomicU32::new(0.0_f32.to_bits()),
            gain: AtomicU32::new(0.0_f32.to_bits()),
            waker: OnceLock::new(),
        }
    }

    /// Wakes `thread` after every capture push from now on: the worker then takes samples when
    /// they land instead of on a fixed tick. Lock- and allocation-free in the callback.
    pub(super) fn wake_on_push(&self, thread: Thread) {
        let _ = self.waker.set(thread);
    }

    /// Samples queued, as the worker sees them.
    pub(super) fn len(&self) -> usize {
        let head = self.head.load(Ordering::Acquire);
        self.tail
            .load(Ordering::Acquire)
            .wrapping_sub(head)
            .min(self.slots.len())
    }

    /// Downmixes one device callback's interleaved frames to mono `f32` and
    /// pushes them, converting from `T` first. `T` is `f32` on WASAPI and
    /// CoreAudio, and `f32` or `i16` on ALSA (see `streams::select_stream_config`).
    pub(super) fn push_interleaved_mono<T>(&self, samples: &[T], channels: usize)
    where
        T: Sample,
        f32: FromSample<T>,
    {
        if channels == 0 {
            return;
        }
        let frames = samples.len() / channels;
        self.push_with(frames, |frame| {
            samples[frame * channels..(frame + 1) * channels]
                .iter()
                .map(|&sample| f32::from_sample(sample))
                .sum::<f32>()
                / channels as f32
        });
    }

    /// Fills one device callback's interleaved output frames from the mono
    /// `f32` queue, converting to `T` (see [`Self::push_interleaved_mono`]
    /// for which `T` a device callback uses).
    pub(super) fn fill_interleaved<T>(&self, output: &mut [T], channels: usize)
    where
        T: Sample + FromSample<f32>,
    {
        if channels == 0 {
            output.fill(T::EQUILIBRIUM);
            return;
        }
        let head = self.head.load(Ordering::Relaxed);
        let available = self.tail.load(Ordering::Acquire).wrapping_sub(head);
        let mut hold = f32::from_bits(self.hold.load(Ordering::Relaxed));
        let mut gain = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let mut taken = 0_usize;
        let mut missing = 0_u64;
        for frame in output.chunks_exact_mut(channels) {
            let sample = if taken < available {
                let slot = head.wrapping_add(taken) % self.slots.len();
                let sample = f32::from_bits(self.slots[slot].load(Ordering::Relaxed));
                taken += 1;
                gain = (gain + FADE_IN_STEP).min(1.0);
                hold = if gain < 1.0 {
                    hold * UNDERRUN_DECAY
                } else {
                    sample
                };
                sample * gain + hold * (1.0 - gain)
            } else {
                missing += 1;
                gain = 0.0;
                hold *= UNDERRUN_DECAY;
                hold
            };
            frame.fill(T::from_sample(sample));
        }
        let remainder = output.len() % channels;
        if remainder != 0 {
            let remainder_start = output.len() - remainder;
            output[remainder_start..].fill(T::EQUILIBRIUM);
        }
        self.head.store(head.wrapping_add(taken), Ordering::Release);
        self.hold.store(hold.to_bits(), Ordering::Relaxed);
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
        if missing > 0 {
            self.missing.fetch_add(missing, Ordering::Relaxed);
        }
    }

    /// Pushes `samples`, returning how many did not fit.
    pub(super) fn push(&self, samples: &[f32]) -> usize {
        self.push_with(samples.len(), |index| samples[index])
    }

    pub(super) fn drain(&self, max_samples: usize) -> Vec<f32> {
        let head = self.head.load(Ordering::Relaxed);
        let available = self.tail.load(Ordering::Acquire).wrapping_sub(head);
        let count = max_samples.min(available);
        let samples = (0..count)
            .map(|offset| {
                let slot = head.wrapping_add(offset) % self.slots.len();
                f32::from_bits(self.slots[slot].load(Ordering::Relaxed))
            })
            .collect();
        self.head.store(head.wrapping_add(count), Ordering::Release);
        samples
    }

    pub(super) fn report(&self) -> CallbackRingReport {
        CallbackRingReport {
            dropped: self.dropped.load(Ordering::Relaxed),
            missing: self.missing.load(Ordering::Relaxed),
        }
    }

    /// Pushes `count` samples, the `index`th being `sample(index)`, as far as
    /// they fit; returns how many did not.
    fn push_with(&self, count: usize, mut sample: impl FnMut(usize) -> f32) -> usize {
        let tail = self.tail.load(Ordering::Relaxed);
        let queued = tail.wrapping_sub(self.head.load(Ordering::Acquire));
        let accepted = count.min(self.slots.len().saturating_sub(queued));
        for index in 0..accepted {
            let slot = tail.wrapping_add(index) % self.slots.len();
            let value = sample(index).clamp(-1.0, 1.0);
            self.slots[slot].store(value.to_bits(), Ordering::Relaxed);
        }
        self.tail
            .store(tail.wrapping_add(accepted), Ordering::Release);
        if accepted > 0
            && let Some(waker) = self.waker.get()
        {
            waker.unpark();
        }
        let refused = count - accepted;
        if refused > 0 {
            self.dropped.fetch_add(
                u64::try_from(refused).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
        }
        refused
    }
}

#[derive(Clone, Copy)]
pub(super) struct CallbackRingReport {
    pub(super) dropped: u64,
    pub(super) missing: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPACITY: usize = 9_600;

    /// Code review P5 #7: a capture push wakes the registered worker at once.
    #[test]
    fn a_capture_push_wakes_the_registered_thread() {
        let ring = std::sync::Arc::new(CallbackRing::new(CAPACITY));
        ring.wake_on_push(std::thread::current());
        let pusher = std::sync::Arc::clone(&ring);
        let started = std::time::Instant::now();
        let push = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            pusher.push_interleaved_mono(&[0.25_f32; 480], 1);
        });
        while ring.len() == 0 {
            std::thread::park_timeout(std::time::Duration::from_secs(5));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        push.join().unwrap();
    }

    /// A ring whose output side already plays at full gain, as it does once
    #[test]
    fn a_stereo_tap_push_wakes_the_registered_thread() {
        let ring = std::sync::Arc::new(CallbackRing::new(CAPACITY));
        ring.wake_on_push(std::thread::current());
        let pusher = std::sync::Arc::clone(&ring);
        let started = std::time::Instant::now();
        let push = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            pusher.push(&[0.25; 960]);
        });
        while ring.len() == 0 && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::park_timeout(std::time::Duration::from_secs(5));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(ring.len(), 960);
        push.join().unwrap();
    }

    /// A ring whose output side already plays at full gain, as it does once
    /// the first samples have faded in.
    fn playing_ring() -> CallbackRing {
        let ring = CallbackRing::new(CAPACITY);
        let fade_in = (1.0 / FADE_IN_STEP) as usize;
        ring.push(&vec![0.0; fade_in]);
        let mut output = vec![0.0_f32; fade_in];
        ring.fill_interleaved(&mut output, 1);
        ring
    }

    #[test]
    fn full_ring_refuses_what_does_not_fit_and_counts_it() {
        let ring = CallbackRing::new(CAPACITY);
        assert_eq!(ring.push(&vec![0.1; CAPACITY]), 0);
        assert_eq!(ring.push(&[0.8, 0.9]), 2);
        assert_eq!(ring.len(), CAPACITY);
        let samples = ring.drain(CAPACITY);
        assert_eq!(samples.len(), CAPACITY);
        assert!(samples.iter().all(|sample| *sample == 0.1));
        assert_eq!(ring.report().dropped, 2);
        assert_eq!(ring.len(), 0);
    }

    #[test]
    fn callback_output_duplicates_mono_and_decays_through_underflow() {
        let ring = playing_ring();
        ring.push(&[0.25, -0.5]);
        let mut output: [f32; 6] = [1.0; 6];
        ring.fill_interleaved(&mut output, 2);
        let decayed = -0.5 * UNDERRUN_DECAY;
        assert_eq!(output, [0.25, 0.25, -0.5, -0.5, decayed, decayed]);
        assert_eq!(ring.report().missing, 1);
    }

    #[test]
    fn interleaved_capture_downmixes_without_growth() {
        let ring = CallbackRing::new(CAPACITY);
        let samples: [f32; 4] = [1.0, -1.0, 0.5, 0.25];
        ring.push_interleaved_mono(&samples, 2);
        assert_eq!(ring.drain(4), vec![0.0, 0.375]);
    }

    #[test]
    fn interleaved_capture_downmixes_i16_like_alsa_hardware() {
        // Plain ALSA hardware devices (no PipeWire/dmix in the way) commonly
        // offer only I16 (plan slice V7); the ring must downmix that the same
        // way it downmixes F32. Values are exact negative powers of two so
        // the i16<->f32 conversion has no rounding to account for.
        let ring = CallbackRing::new(CAPACITY);
        let samples: [i16; 4] = [16_384, -16_384, 8_192, 4_096];
        ring.push_interleaved_mono(&samples, 2);
        assert_eq!(ring.drain(2), vec![0.0, 0.1875]);
    }

    #[test]
    fn callback_output_converts_to_i16_like_alsa_hardware() {
        let ring = playing_ring();
        ring.push(&[0.25, -0.5]);
        let mut output: [i16; 6] = [1; 6];
        ring.fill_interleaved(&mut output, 2);
        let decayed = i16::from_sample(-0.5 * UNDERRUN_DECAY);
        assert_eq!(output, [8_192, 8_192, -16_384, -16_384, decayed, decayed]);
        assert_eq!(ring.report().missing, 1);
    }

    /// A 440 Hz tone at half scale moves at most 0.029 per 48 kHz sample.
    /// Running dry mid-tone and resuming may add the decay's step (3 % of
    /// the held value) and the fade's (1/64 of the gap between the tone and
    /// the held value), well under 0.1; a cut to silence or a restart at
    /// full gain would step by up to 0.5.
    #[test]
    fn dry_output_trails_off_and_resumes_without_a_step() {
        let tone =
            |index: usize| (std::f32::consts::TAU * 440.0 * index as f32 / 48_000.0).sin() * 0.5;
        let ring = CallbackRing::new(CAPACITY);
        let mut played = Vec::new();
        let mut next = 0;
        // Ten 10 ms callbacks fed in time, three dry ones, then ten more.
        for callback in 0..23 {
            if !(10..13).contains(&callback) {
                let samples = (next..next + 480).map(tone).collect::<Vec<_>>();
                ring.push(&samples);
                next += 480;
            }
            let mut output = [0.0_f32; 480];
            ring.fill_interleaved(&mut output, 1);
            played.extend(output);
        }

        let worst = played
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(worst < 0.1, "output stepped by {worst}");
        assert_eq!(ring.report().missing, 3 * 480);
        assert!(
            played[13 * 480 - 1].abs() < 0.01,
            "the underrun did not trail off"
        );
    }
}
