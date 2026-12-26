//! What the speakers played while the microphone recorded, for the echo canceller.
//!
//! [`ReferenceFeed`] is the audio worker's. It takes what the output callback played of this app
//! and, where a tap of the system runs, the whole system's output (`system_tap`), and hands each
//! capture frame what was played since the last one. Both sides ran on the devices' own clocks,
//! so the pair stays aligned through pauses, underruns, trims and the playback's steering, none
//! of which a reference taken at the session's tick knows about.
//!
//! The system's output is one reference for everything the microphone hears back: this app is in
//! it too, so all of it shares one delay. It is used only while it is trustworthy, which it says
//! itself: it has carried sound (a tap refused by the system delivers silence), it still arrives,
//! and it is not silent while this app plays. Otherwise the frame gets this app's own sound, from
//! the very next frame on.
//!
//! Samples stay in these queues, are compared with the microphone and are gone: none is sent,
//! stored or logged.

use std::collections::VecDeque;

use hub_audio::{EchoReference, PROCESSING_BLOCK_SAMPLES, SAMPLE_RATE_HZ};

use crate::{MonoResampler, ResamplerError};

/// Reference blocks a capture frame may bring beyond its own two before the excess counts as
/// played while capture was lost: 30 ms, the most callbacks of 10 to 20 ms leave over.
const SPARE_BLOCKS: usize = 3;
/// How much this app plays without a word from the tap before the tap counts as stalled, 100 ms.
const STALLED_AFTER: usize = SAMPLE_RATE_HZ as usize / 10;
/// How long this app plays sound, by its own count, while the tap brings silence before the tap
/// is distrusted, 200 ms: longer than any tap is late.
const SILENT_AFTER: usize = SAMPLE_RATE_HZ as usize / 5;
/// This app counts as playing sound above this level, about -50 dBFS.
const SOUNDING: f32 = 0.003;
/// The most a queue holds, 500 ms: a worker that stood still longer has nothing left to pair.
const MAX_SAMPLES: usize = SAMPLE_RATE_HZ as usize / 2;

/// Whether the tap's output can be used now.
#[derive(Debug, Default)]
struct Trust {
    /// It has carried sound since it was last found silent.
    heard: bool,
    /// Samples this app played since the tap last delivered anything.
    without_tap: usize,
    /// Samples of sound this app played since the tap last carried any.
    unheard: usize,
}

impl Trust {
    fn holds(&self) -> bool {
        self.heard && self.without_tap <= STALLED_AFTER
    }

    fn played(&mut self, samples: &[f32]) {
        self.without_tap = self.without_tap.saturating_add(samples.len());
        if samples.iter().any(|sample| sample.abs() > SOUNDING) {
            self.unheard = self.unheard.saturating_add(samples.len());
        }
        if self.unheard > SILENT_AFTER {
            self.heard = false;
        }
    }

    fn tapped(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.without_tap = 0;
        if samples.iter().any(|&sample| sample != 0.0) {
            self.heard = true;
            self.unheard = 0;
        }
    }
}

/// See the module doc.
pub(crate) struct ReferenceFeed {
    /// `None` when the output runs at 48 kHz.
    resampler: Option<MonoResampler>,
    device: Vec<f32>,
    own: VecDeque<f32>,
    system: VecDeque<f32>,
    /// Blocks of the tap still to drop, for capture that was lost.
    system_excess: usize,
    trust: Trust,
}

impl ReferenceFeed {
    pub(crate) fn new(output_rate_hz: u32) -> Result<Self, ResamplerError> {
        Ok(Self {
            resampler: (output_rate_hz != SAMPLE_RATE_HZ)
                .then(|| MonoResampler::capture_to_hub(output_rate_hz))
                .transpose()?,
            device: Vec::new(),
            own: VecDeque::new(),
            system: VecDeque::new(),
            system_excess: 0,
            trust: Trust::default(),
        })
    }

    /// Takes what the output callback played, at the output's rate.
    pub(crate) fn played(&mut self, samples: &[f32]) -> Result<(), ResamplerError> {
        self.trust.played(samples);
        let Some(resampler) = &mut self.resampler else {
            push(&mut self.own, samples);
            return Ok(());
        };
        self.device.extend_from_slice(samples);
        let needed = resampler.input_frames_next();
        let mut taken = 0;
        while self.device.len() - taken >= needed {
            let output = resampler.process(&self.device[taken..taken + needed])?;
            push(&mut self.own, output);
            taken += needed;
        }
        self.device.drain(..taken);
        Ok(())
    }

    /// Takes what the system's tap delivered, at 48 kHz.
    pub(crate) fn tapped(&mut self, samples: &[f32]) {
        self.trust.tapped(samples);
        push(&mut self.system, samples);
    }

    /// What was played since the last capture frame, for the next one of the `ready` that came
    /// with this pass.
    pub(crate) fn take(&mut self, ready: usize) -> EchoReference {
        let ready = ready.max(1);
        let waiting = self.own.len() / PROCESSING_BLOCK_SAMPLES;
        // More than the frames account for: their capture was lost, and what was played
        // meanwhile would push every later frame's reference back by as much.
        let excess = match waiting.saturating_sub(2 * ready) {
            excess if excess > SPARE_BLOCKS => excess,
            _ => 0,
        };
        self.own.drain(..excess * PROCESSING_BLOCK_SAMPLES);
        self.system_excess = self.system_excess.saturating_add(excess);
        let late = self
            .system_excess
            .min(self.system.len() / PROCESSING_BLOCK_SAMPLES);
        self.system.drain(..late * PROCESSING_BLOCK_SAMPLES);
        self.system_excess -= late;

        let own = share(&mut self.own, ready);
        let system = share(&mut self.system, ready);
        let dropped = u32::try_from(excess).unwrap_or(u32::MAX);
        if self.trust.holds() {
            EchoReference::new(system, true, dropped)
        } else {
            EchoReference::new(own, false, dropped)
        }
    }
}

/// Appends `samples`, keeping the newest [`MAX_SAMPLES`].
fn push(queue: &mut VecDeque<f32>, samples: &[f32]) {
    queue.extend(samples);
    let excess = queue.len().saturating_sub(MAX_SAMPLES);
    // Whole blocks, so the queue's blocks stay where they were.
    queue.drain(
        ..excess
            .next_multiple_of(PROCESSING_BLOCK_SAMPLES)
            .min(queue.len()),
    );
}

/// One frame's share of the whole blocks waiting for `ready` frames.
fn share(queue: &mut VecDeque<f32>, ready: usize) -> Vec<i16> {
    let blocks = (queue.len() / PROCESSING_BLOCK_SAMPLES).div_ceil(ready);
    queue
        .drain(..blocks * PROCESSING_BLOCK_SAMPLES)
        .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = PROCESSING_BLOCK_SAMPLES;

    fn feed() -> ReferenceFeed {
        ReferenceFeed::new(SAMPLE_RATE_HZ).unwrap()
    }

    /// `blocks` blocks, each sample of block `n` worth `first + n` steps of 1/1000.
    fn numbered(first: usize, blocks: usize) -> Vec<f32> {
        (0..blocks * BLOCK)
            .map(|index| (first + index / BLOCK) as f32 / 1_000.0)
            .collect()
    }

    fn numbers(reference: &EchoReference) -> Vec<usize> {
        reference
            .pcm()
            .chunks_exact(BLOCK)
            .map(|block| (f32::from(block[0]) / f32::from(i16::MAX) * 1_000.0).round() as usize)
            .collect()
    }

    #[test]
    fn each_frame_gets_what_was_played_since_the_last_one_in_order() {
        let mut feed = feed();
        feed.played(&numbered(1, 2)).unwrap();
        assert_eq!(numbers(&feed.take(1)), [1, 2]);
        feed.played(&numbered(3, 3)).unwrap();
        assert_eq!(numbers(&feed.take(1)), [3, 4, 5], "a late block comes too");
        assert!(numbers(&feed.take(1)).is_empty());
        // Two frames in one pass share evenly.
        feed.played(&numbered(6, 4)).unwrap();
        assert_eq!(numbers(&feed.take(2)), [6, 7]);
        assert_eq!(numbers(&feed.take(1)), [8, 9]);
    }

    /// The microphone delivered nothing for 200 ms: the reference of that time goes with it.
    #[test]
    fn what_was_played_while_capture_was_lost_is_dropped() {
        let mut feed = feed();
        feed.played(&numbered(1, 22)).unwrap();
        let reference = feed.take(1);
        assert_eq!(numbers(&reference), [21, 22]);
        assert_eq!(reference.dropped(), 20);
    }

    #[test]
    fn a_worker_held_up_with_all_its_capture_loses_nothing() {
        let mut feed = feed();
        feed.played(&numbered(1, 20)).unwrap();
        let handed: Vec<usize> = (0..10)
            .rev()
            .flat_map(|left| {
                let reference = feed.take(left + 1);
                assert_eq!(reference.dropped(), 0);
                numbers(&reference)
            })
            .collect();
        assert_eq!(handed, (1..=20).collect::<Vec<_>>());
    }

    #[test]
    fn the_tap_is_used_once_it_carried_sound_and_dropped_when_it_stalls() {
        let mut feed = feed();
        feed.played(&numbered(100, 2)).unwrap();
        feed.tapped(&vec![0.0; 2 * BLOCK]);
        assert!(!feed.take(1).is_system(), "silence proves nothing");
        feed.played(&numbered(100, 2)).unwrap();
        feed.tapped(&numbered(200, 2));
        let reference = feed.take(1);
        assert!(reference.is_system());
        assert_eq!(numbers(&reference), [200, 201]);
        // It stops delivering: within 120 ms this app's own sound takes over again, whole.
        let mut own_after = None;
        for frame in 1..=10 {
            feed.played(&numbered(300, 2)).unwrap();
            let reference = feed.take(1);
            if !reference.is_system() {
                assert_eq!(numbers(&reference), [300, 301]);
                own_after.get_or_insert(frame);
            }
        }
        assert_eq!(own_after, Some(6));
        // And it comes back by itself.
        feed.played(&numbered(400, 2)).unwrap();
        feed.tapped(&numbered(500, 2));
        assert!(feed.take(1).is_system());
    }

    /// macOS hands a refused tap silence and no error: this app's own sound proves it wrong.
    #[test]
    fn a_tap_that_stays_silent_while_this_app_plays_is_not_used() {
        let mut feed = feed();
        feed.tapped(&numbered(1, 2));
        feed.played(&numbered(100, 2)).unwrap();
        assert!(feed.take(1).is_system());
        let mut system = 0;
        for _ in 0..50 {
            feed.played(&numbered(100, 2)).unwrap();
            feed.tapped(&vec![0.0; 2 * BLOCK]);
            system += usize::from(feed.take(1).is_system());
        }
        assert!(system <= 10, "{system} frames of 20 ms without a reference");
        // Silence while nothing of ours plays says nothing against the tap.
        feed.tapped(&numbered(1, 2));
        for _ in 0..200 {
            feed.played(&vec![0.0; 2 * BLOCK]).unwrap();
            feed.tapped(&vec![0.0; 2 * BLOCK]);
            assert!(feed.take(1).is_system());
        }
    }

    #[test]
    fn a_44_1_khz_output_is_handed_over_at_48_khz() {
        let mut feed = ReferenceFeed::new(44_100).unwrap();
        let mut handed = 0;
        for _ in 0..100 {
            feed.played(&vec![0.1; 441]).unwrap();
            handed += feed.take(1).pcm().len();
        }
        assert!((47_000..=48_000).contains(&handed), "{handed}");
    }
}
