//! The native capture's pace (pure): one step every frame interval of the
//! share's rate, the same rules as the page's encoder pacer
//! (`src/features/screenShare/encodeRuntime.ts`):
//!
//! - a step that finds a new picture encodes it;
//! - a step that finds none encodes the last picture again, every step for
//!   [`IDLE_FULL_RATE_US`] after the last new picture (a game's hitch, a
//!   capture that skips), then once every [`IDLE_REPEAT_US`] (a still screen:
//!   the viewers' picture never counts as frozen);
//! - a keyframe request is served at the next step, from the last picture if
//!   nothing new came;
//! - one picture per step at most, so the output never bursts.

/// How long after the last new picture the last one is repeated every step.
pub(crate) const IDLE_FULL_RATE_US: u64 = 1_000_000;
/// How often the last picture is repeated once the source has been still for longer.
pub(crate) const IDLE_REPEAT_US: u64 = 1_000_000;

/// What one step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Encode the new picture.
    Fresh { keyframe: bool },
    /// Encode the last picture again.
    Repeat { keyframe: bool },
    /// Nothing this step.
    Idle,
}

/// The pace of one capture.
#[derive(Debug)]
pub(crate) struct Pump {
    interval_us: u64,
    last_fresh_us: Option<u64>,
    last_sent_us: Option<u64>,
    keyframe: bool,
}

impl Pump {
    /// A pace of `fps` steps a second; the first picture is a keyframe.
    pub(crate) fn new(fps: u8) -> Self {
        Self {
            interval_us: Self::interval_of(fps),
            last_fresh_us: None,
            last_sent_us: None,
            keyframe: true,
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

    /// The next step makes a keyframe.
    pub(crate) fn request_keyframe(&mut self) {
        self.keyframe = true;
    }

    /// A step that made no picture after all (the encoder turned it away, or
    /// there was none to repeat): a requested keyframe waits for the next.
    pub(crate) fn missed(&mut self, keyframe: bool) {
        self.keyframe |= keyframe;
    }

    /// The step at `now_us`, with or without a new picture; `have_last` says
    /// whether there is a picture to repeat.
    pub(crate) fn step(&mut self, now_us: u64, fresh: bool, have_last: bool) -> Step {
        let keyframe = self.keyframe;
        if fresh {
            self.keyframe = false;
            self.last_fresh_us = Some(now_us);
            self.last_sent_us = Some(now_us);
            return Step::Fresh { keyframe };
        }
        if !have_last {
            return Step::Idle;
        }
        let since_fresh = self
            .last_fresh_us
            .map_or(u64::MAX, |at| now_us.saturating_sub(at));
        let since_sent = self
            .last_sent_us
            .map_or(u64::MAX, |at| now_us.saturating_sub(at));
        let repeat = keyframe || since_fresh < IDLE_FULL_RATE_US || since_sent >= IDLE_REPEAT_US;
        if !repeat {
            return Step::Idle;
        }
        self.keyframe = false;
        self.last_sent_us = Some(now_us);
        Step::Repeat { keyframe }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_picture_is_a_keyframe_and_new_pictures_are_encoded_each_step() {
        let mut pump = Pump::new(60);
        assert_eq!(pump.interval_us(), 16_666);
        assert_eq!(pump.step(0, true, false), Step::Fresh { keyframe: true });
        assert_eq!(
            pump.step(16_666, true, true),
            Step::Fresh { keyframe: false }
        );
    }

    #[test]
    fn nothing_happens_before_the_first_picture() {
        let mut pump = Pump::new(30);
        assert_eq!(pump.step(0, false, false), Step::Idle);
        assert_eq!(
            pump.step(33_333, true, false),
            Step::Fresh { keyframe: true }
        );
    }

    #[test]
    fn a_still_source_is_repeated_every_step_for_a_second_then_once_a_second() {
        let mut pump = Pump::new(10);
        pump.step(0, true, false);
        let steps: Vec<Step> = (1..=30_u64)
            .map(|index| pump.step(index * 100_000, false, true))
            .collect();
        let repeats: Vec<u64> = steps
            .iter()
            .zip(1_u64..)
            .filter(|(step, _)| matches!(step, Step::Repeat { .. }))
            .map(|(_, index)| index * 100_000)
            .collect();
        // Every step of the first second, then at 2 s and 3 s.
        assert_eq!(
            repeats,
            [
                100_000, 200_000, 300_000, 400_000, 500_000, 600_000, 700_000, 800_000, 900_000,
                1_900_000, 2_900_000
            ]
        );
    }

    #[test]
    fn a_keyframe_request_is_served_at_the_next_step_from_the_last_picture() {
        let mut pump = Pump::new(30);
        pump.step(0, true, false);
        for index in 1..=90_u64 {
            pump.step(index * 33_333, false, true);
        }
        pump.request_keyframe();
        assert_eq!(
            pump.step(91 * 33_333, false, true),
            Step::Repeat { keyframe: true }
        );
        assert_eq!(pump.step(92 * 33_333, false, true), Step::Idle);
    }

    #[test]
    fn a_missed_keyframe_waits_for_the_next_step() {
        let mut pump = Pump::new(30);
        assert_eq!(pump.step(0, true, false), Step::Fresh { keyframe: true });
        pump.missed(true);
        assert_eq!(
            pump.step(33_333, true, true),
            Step::Fresh { keyframe: true }
        );
    }

    #[test]
    fn the_pace_follows_a_new_frame_rate() {
        let mut pump = Pump::new(60);
        pump.set_fps(30);
        assert_eq!(pump.interval_us(), 33_333);
    }
}
