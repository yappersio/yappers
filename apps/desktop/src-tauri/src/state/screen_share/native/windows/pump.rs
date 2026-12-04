//! The native capture's pace (pure): one step every frame interval of the
//! share's rate, with the rules of real-time encoders (libwebrtc's frame
//! dropper and keyframe handling):
//!
//! - a step that finds a new picture encodes it;
//! - a step that finds none encodes the last picture again every
//!   [`REPEAT_EVERY_US`] for [`IDLE_FULL_RATE_US`] after the last new
//!   picture (a game's hitch, a source that skips), then once every
//!   [`IDLE_REPEAT_US`] (a still screen: the viewers' picture never counts
//!   as frozen); a source slower than the step rate is not filled up with
//!   copies;
//! - keyframes go through one limiter: at most one every
//!   [`KEYFRAME_INTERVAL_US`], whatever asked (the share for a viewer, or a
//!   frame the share turned back); only the capture's start skips it: its
//!   first picture, and every refusal until the share took a frame (a
//!   capture that replaces another runs before the share takes its frames,
//!   so its first keyframes are turned back). A request is served from the
//!   last picture if nothing new came;
//! - frames are dropped *before* they are encoded: while the share's queue is
//!   under pressure, and after a frame it turned back until the keyframe
//!   that starts the chain again (a frame encoded meanwhile would only be
//!   turned back too). A new picture dropped is encoded at the next step that
//!   may; a repeat of a still picture is not due then, nothing is dropped;
//! - one picture per step at most, so the output never bursts.

use super::super::report::KeyframeCause;

/// How long after the last new picture the last one is repeated at
/// [`REPEAT_EVERY_US`].
pub(crate) const IDLE_FULL_RATE_US: u64 = 1_000_000;
/// How often the last picture is repeated shortly after the last new one.
pub(crate) const REPEAT_EVERY_US: u64 = 250_000;
/// How often the last picture is repeated once the source has been still for longer.
pub(crate) const IDLE_REPEAT_US: u64 = 1_000_000;
/// The least time between two keyframes, as the share's own limiter
/// (`hub_app` `KEYFRAME_INTERVAL`).
pub(crate) const KEYFRAME_INTERVAL_US: u64 = 1_000_000;

/// What one step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Encode the new picture, as a keyframe for the cause given.
    Fresh { keyframe: Option<KeyframeCause> },
    /// Encode the last picture again.
    Repeat { keyframe: Option<KeyframeCause> },
    /// A picture was due and is dropped before the encoder: the share's
    /// queue is under pressure (`pressure`), or the chain waits for a
    /// keyframe the limiter does not allow yet.
    Drop { pressure: bool },
    /// Nothing this step.
    Idle,
}

/// The pace of one capture.
#[derive(Debug)]
pub(crate) struct Pump {
    interval_us: u64,
    last_fresh_us: Option<u64>,
    last_sent_us: Option<u64>,
    /// A keyframe is wanted, and why (the first reason kept).
    wanted: Option<KeyframeCause>,
    last_keyframe_us: Option<u64>,
    /// The keyframe time before the last one, put back when that one had no
    /// picture after all.
    keyframe_before_us: Option<u64>,
    /// The share turned a frame back: what follows needs a keyframe first.
    broken: bool,
    /// A new picture was dropped and not encoded yet.
    unsent: bool,
    /// The share took one of this capture's frames.
    taken: bool,
}

impl Pump {
    /// A pace of `fps` steps a second; the first picture is a keyframe.
    pub(crate) fn new(fps: u8) -> Self {
        Self {
            interval_us: Self::interval_of(fps),
            last_fresh_us: None,
            last_sent_us: None,
            wanted: Some(KeyframeCause::Start),
            last_keyframe_us: None,
            keyframe_before_us: None,
            broken: false,
            unsent: false,
            taken: false,
        }
    }

    fn interval_of(fps: u8) -> u64 {
        1_000_000 / u64::from(fps.max(1))
    }

    /// The time between two steps, in microseconds.
    pub(crate) const fn interval_us(&self) -> u64 {
        self.interval_us
    }

    /// From now on, `fps` steps a second.
    pub(crate) fn set_fps(&mut self, fps: u8) {
        self.interval_us = Self::interval_of(fps);
    }

    /// A keyframe is wanted for `cause`, as soon as the limiter allows.
    pub(crate) fn request_keyframe(&mut self, cause: KeyframeCause) {
        self.wanted.get_or_insert(cause);
    }

    /// The share took a frame.
    pub(crate) fn taken(&mut self) {
        self.taken = true;
    }

    /// The share turned a frame back: nothing more is encoded until the
    /// keyframe the limiter allows next. Before the share took any frame of
    /// this capture, the start's keyframe is simply wanted again, past the
    /// limiter.
    pub(crate) fn refused(&mut self) {
        if !self.taken {
            self.wanted = Some(KeyframeCause::Start);
            return;
        }
        self.broken = true;
        self.request_keyframe(KeyframeCause::Refusal);
    }

    /// Whether the chain is broken until the next keyframe.
    pub(crate) const fn broken(&self) -> bool {
        self.broken
    }

    /// A step that had no picture to encode after all: a keyframe it was to
    /// be waits for the next.
    pub(crate) fn missed(&mut self, keyframe: Option<KeyframeCause>) {
        if let Some(cause) = keyframe {
            self.wanted.get_or_insert(cause);
            self.last_keyframe_us = self.keyframe_before_us;
        }
    }

    /// Whether the limiter lets a wanted keyframe out at `now_us`.
    fn keyframe_due(&self, now_us: u64) -> bool {
        match self.wanted {
            None => false,
            Some(KeyframeCause::Start) => true,
            Some(_) => self
                .last_keyframe_us
                .is_none_or(|at| now_us.saturating_sub(at) >= KEYFRAME_INTERVAL_US),
        }
    }

    /// The step at `now_us`, with or without a new picture; `have_last` says
    /// whether there is a picture to repeat, `pressured` whether the share's
    /// queue is under pressure.
    pub(crate) fn step(
        &mut self,
        now_us: u64,
        fresh: bool,
        have_last: bool,
        pressured: bool,
    ) -> Step {
        let fresh = fresh || (self.unsent && have_last);
        if !fresh && !have_last {
            return Step::Idle;
        }
        let due = self.keyframe_due(now_us);
        let since = |at: Option<u64>| at.map_or(u64::MAX, |at| now_us.saturating_sub(at));
        let repeat_due = if since(self.last_fresh_us) < IDLE_FULL_RATE_US {
            since(self.last_sent_us) >= REPEAT_EVERY_US
        } else {
            since(self.last_sent_us) >= IDLE_REPEAT_US
        };
        if !fresh && !due && !repeat_due {
            return Step::Idle;
        }
        if fresh {
            self.last_fresh_us = Some(now_us);
        }
        if pressured || (self.broken && !due) {
            if !fresh {
                // Only the still picture again: nothing new is lost.
                return Step::Idle;
            }
            self.unsent = true;
            return Step::Drop {
                pressure: pressured,
            };
        }
        let keyframe = if due {
            self.keyframe_before_us = self.last_keyframe_us;
            self.last_keyframe_us = Some(now_us);
            self.broken = false;
            self.wanted.take()
        } else {
            None
        };
        self.unsent = false;
        self.last_sent_us = Some(now_us);
        if fresh {
            Step::Fresh { keyframe }
        } else {
            Step::Repeat { keyframe }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Option<KeyframeCause> = Some(KeyframeCause::Start);

    #[test]
    fn the_first_picture_is_a_keyframe_and_new_pictures_are_encoded_each_step() {
        let mut pump = Pump::new(60);
        assert_eq!(pump.interval_us(), 16_666);
        assert_eq!(
            pump.step(0, true, false, false),
            Step::Fresh { keyframe: START }
        );
        assert_eq!(
            pump.step(16_666, true, true, false),
            Step::Fresh { keyframe: None }
        );
    }

    #[test]
    fn nothing_happens_before_the_first_picture() {
        let mut pump = Pump::new(30);
        assert_eq!(pump.step(0, false, false, false), Step::Idle);
        assert_eq!(
            pump.step(33_333, true, false, false),
            Step::Fresh { keyframe: START }
        );
    }

    fn repeats(pump: &mut Pump, step_us: u64, steps: u64) -> Vec<u64> {
        (1..=steps)
            .filter_map(|index| {
                let now = index * step_us;
                matches!(pump.step(now, false, true, false), Step::Repeat { .. }).then_some(now)
            })
            .collect()
    }

    #[test]
    fn a_still_source_is_repeated_four_times_a_second_then_once_a_second() {
        let mut pump = Pump::new(10);
        pump.step(0, true, false, false);
        // Every 250 ms within the first second, then once a second.
        assert_eq!(
            repeats(&mut pump, 50_000, 60),
            [250_000, 500_000, 750_000, 1_750_000, 2_750_000]
        );
    }

    #[test]
    fn a_source_slower_than_the_steps_is_not_filled_with_copies() {
        // A 40 fps game in a 60 fps share: every third step finds nothing.
        let mut pump = Pump::new(60);
        let mut encoded = 0;
        let mut copies = 0;
        for index in 0..60_u64 {
            match pump.step(index * 16_666, index % 3 != 2, true, false) {
                Step::Fresh { .. } => encoded += 1,
                Step::Repeat { .. } => copies += 1,
                _ => {}
            }
        }
        assert_eq!((encoded, copies), (40, 0));
    }

    #[test]
    fn keyframes_go_through_the_limiter_whatever_asked() {
        let mut pump = Pump::new(30);
        assert_eq!(
            pump.step(0, true, false, false),
            Step::Fresh { keyframe: START }
        );
        // A viewer asks at once: it waits for the second.
        pump.request_keyframe(KeyframeCause::Share);
        assert_eq!(
            pump.step(33_333, true, true, false),
            Step::Fresh { keyframe: None }
        );
        // Another request meanwhile is served by the same keyframe.
        pump.request_keyframe(KeyframeCause::Refusal);
        assert_eq!(
            pump.step(1_000_000, true, true, false),
            Step::Fresh {
                keyframe: Some(KeyframeCause::Share)
            }
        );
        assert_eq!(
            pump.step(1_033_333, true, true, false),
            Step::Fresh { keyframe: None }
        );
    }

    #[test]
    fn a_keyframe_request_is_served_from_the_last_picture() {
        let mut pump = Pump::new(30);
        pump.step(0, true, false, false);
        for index in 1..=90_u64 {
            pump.step(index * 33_333, false, true, false);
        }
        pump.request_keyframe(KeyframeCause::Share);
        assert_eq!(
            pump.step(91 * 33_333, false, true, false),
            Step::Repeat {
                keyframe: Some(KeyframeCause::Share)
            }
        );
        assert_eq!(pump.step(92 * 33_333, false, true, false), Step::Idle);
    }

    #[test]
    fn a_refused_frame_drops_frames_before_the_encoder_until_the_next_allowed_keyframe() {
        let mut pump = Pump::new(30);
        pump.step(0, true, false, false);
        pump.taken();
        pump.refused();
        let mut dropped = 0;
        let mut index = 1_u64;
        let served = loop {
            match pump.step(index * 33_333, true, true, false) {
                Step::Drop { pressure: false } => dropped += 1,
                other => break (index * 33_333, other),
            }
            index += 1;
        };
        // One keyframe, one second after the last: no storm.
        assert_eq!(
            served.1,
            Step::Fresh {
                keyframe: Some(KeyframeCause::Refusal)
            }
        );
        assert!(served.0 >= KEYFRAME_INTERVAL_US);
        assert_eq!(dropped, 30);
        // A refusal after it (a frame still in flight) waits for the limiter again.
        pump.refused();
        pump.refused();
        assert!(matches!(
            pump.step(served.0 + 33_333, true, true, false),
            Step::Drop { pressure: false }
        ));
    }

    #[test]
    fn pressure_drops_before_the_encoder_and_the_new_picture_goes_out_after() {
        let mut pump = Pump::new(60);
        pump.step(0, true, false, false);
        assert_eq!(
            pump.step(16_666, true, true, true),
            Step::Drop { pressure: true }
        );
        // Nothing new came, but the dropped picture is still due.
        assert_eq!(
            pump.step(33_333, false, true, false),
            Step::Fresh { keyframe: None }
        );
        assert_eq!(pump.step(50_000, false, true, false), Step::Idle);
    }

    #[test]
    fn a_refused_start_keyframe_is_made_again_at_the_next_step() {
        // A capture that replaces another: the share takes its frames only
        // once it is the current one.
        let mut pump = Pump::new(30);
        assert_eq!(
            pump.step(0, true, false, false),
            Step::Fresh { keyframe: START }
        );
        pump.refused();
        assert_eq!(
            pump.step(33_333, true, true, false),
            Step::Fresh { keyframe: START }
        );
        // A delta refused before the share took any frame asks the same.
        assert_eq!(
            pump.step(66_666, true, true, false),
            Step::Fresh { keyframe: None }
        );
        pump.refused();
        assert_eq!(
            pump.step(99_999, true, true, false),
            Step::Fresh { keyframe: START }
        );
        // Once taken, a refusal goes through the limiter.
        pump.taken();
        pump.refused();
        assert!(matches!(
            pump.step(133_332, true, true, false),
            Step::Drop { pressure: false }
        ));
    }

    #[test]
    fn a_still_picture_under_pressure_or_a_broken_chain_counts_no_drop() {
        let mut pump = Pump::new(30);
        pump.step(0, true, false, false);
        pump.taken();
        // A repeat falls due 250 ms later, under pressure: nothing new is lost.
        assert_eq!(pump.step(250_000, false, true, true), Step::Idle);
        pump.refused();
        assert_eq!(pump.step(500_000, false, true, false), Step::Idle);
        assert!(pump.broken());
    }

    #[test]
    fn a_missed_keyframe_waits_for_the_next_step() {
        let mut pump = Pump::new(30);
        assert_eq!(
            pump.step(0, true, false, false),
            Step::Fresh { keyframe: START }
        );
        pump.missed(START);
        assert_eq!(
            pump.step(33_333, true, true, false),
            Step::Fresh { keyframe: START }
        );
    }

    #[test]
    fn the_pace_follows_a_new_frame_rate() {
        let mut pump = Pump::new(60);
        pump.set_fps(30);
        assert_eq!(pump.interval_us(), 33_333);
    }
}
