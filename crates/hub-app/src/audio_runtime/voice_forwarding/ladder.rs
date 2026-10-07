//! How many speakers a forwarder sends one struggling listener
//! (P-VOICE-FORWARDERS section 3.7).
//!
//! Lowering a speaker's Opus bitrate saves little, since headers dominate, and
//! one weak listener must never drag every speaker down. So the forwarder
//! steps that listener's count of forwarded speakers instead, from its
//! receiver reports on the home link, with the thresholds the encoder's own
//! adaptation (`hub_audio::Adaptation`) uses:
//!
//! 1. congested for [`CONGESTED_REPORTS`] reports in a row: one speaker
//!    fewer, down to one;
//! 2. still congested at one for [`REHOME_AFTER_MS`]: the listener is asked to
//!    move, and shows that its connection struggles;
//! 3. clean for [`RECOVERY_REPORTS`] reports in a row: one speaker more, up
//!    to [`VOICE_FORWARD_SPEAKERS`].

use hub_audio::ReceiverReport;

use super::VOICE_FORWARD_SPEAKERS;

/// Congested reports in a row before a step down.
pub(crate) const CONGESTED_REPORTS: u8 = 2;
/// Clean reports in a row before a step up.
pub(crate) const RECOVERY_REPORTS: u8 = 6;
/// How long a listener stays congested at one speaker before it moves.
pub(crate) const REHOME_AFTER_MS: u64 = 10_000;

/// What one receiver report says of a listener's link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkHealth {
    Congested,
    Clean,
    /// Neither: nothing moves, and both runs start over.
    Fair,
}

impl LinkHealth {
    /// A listener's report on the bundles it received.
    pub(crate) fn of(report: &ReceiverReport) -> Self {
        let observed = u32::from(report.received_frames) + u32::from(report.lost_frames);
        let loss_percent = (u32::from(report.lost_frames) * 100)
            .checked_div(observed)
            .unwrap_or(0);
        if loss_percent >= 8
            || report.late_frames >= 2
            || report.send_pressure_drops > 0
            || report.jitter_ms >= 80
        {
            return Self::Congested;
        }
        if report.lost_frames == 0 && report.late_frames == 0 && report.jitter_ms < 40 {
            return Self::Clean;
        }
        Self::Fair
    }
}

/// What a report changed for the listener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LadderStep {
    Hold,
    /// It now gets this many speakers.
    Speakers(usize),
    /// It should move to another forwarder.
    Rehome,
}

/// One listener's place on the ladder (see the module doc).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ListenerLadder {
    speakers: usize,
    congested: u8,
    clean: u8,
    /// Since when it has been congested at one speaker.
    floor_since_ms: Option<u64>,
}

impl Default for ListenerLadder {
    fn default() -> Self {
        Self {
            speakers: VOICE_FORWARD_SPEAKERS,
            congested: 0,
            clean: 0,
            floor_since_ms: None,
        }
    }
}

impl ListenerLadder {
    /// How many speakers the listener gets now.
    pub(crate) const fn speakers(&self) -> usize {
        self.speakers
    }

    /// Takes one report of `health` at `now_ms`.
    pub(crate) fn report(&mut self, health: LinkHealth, now_ms: u64) -> LadderStep {
        match health {
            LinkHealth::Congested => {
                self.clean = 0;
                self.congested = self.congested.saturating_add(1);
                if self.speakers == 1 {
                    let since = *self.floor_since_ms.get_or_insert(now_ms);
                    if now_ms.saturating_sub(since) >= REHOME_AFTER_MS {
                        self.floor_since_ms = None;
                        return LadderStep::Rehome;
                    }
                    return LadderStep::Hold;
                }
                if self.congested < CONGESTED_REPORTS {
                    return LadderStep::Hold;
                }
                self.congested = 0;
                self.speakers -= 1;
                LadderStep::Speakers(self.speakers)
            }
            LinkHealth::Clean => {
                self.congested = 0;
                self.floor_since_ms = None;
                self.clean = self.clean.saturating_add(1);
                if self.clean < RECOVERY_REPORTS || self.speakers == VOICE_FORWARD_SPEAKERS {
                    return LadderStep::Hold;
                }
                self.clean = 0;
                self.speakers += 1;
                LadderStep::Speakers(self.speakers)
            }
            LinkHealth::Fair => {
                self.congested = 0;
                self.clean = 0;
                self.floor_since_ms = None;
                LadderStep::Hold
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(lost_frames: u16, late_frames: u16, jitter_ms: u16) -> ReceiverReport {
        ReceiverReport {
            transport_epoch: 1,
            highest_sequence: 25,
            received_frames: 25 - lost_frames,
            lost_frames,
            late_frames,
            jitter_ms,
            queue_frames: 3,
            send_pressure_drops: 0,
            rtt_ms: 0,
            interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
        }
    }

    #[test]
    fn a_report_reads_as_the_encoders_adaptation_reads_it() {
        assert_eq!(LinkHealth::of(&report(2, 0, 10)), LinkHealth::Congested);
        assert_eq!(LinkHealth::of(&report(0, 2, 10)), LinkHealth::Congested);
        assert_eq!(LinkHealth::of(&report(0, 0, 80)), LinkHealth::Congested);
        assert_eq!(LinkHealth::of(&report(0, 0, 39)), LinkHealth::Clean);
        assert_eq!(LinkHealth::of(&report(1, 0, 10)), LinkHealth::Fair);
        assert_eq!(LinkHealth::of(&report(0, 1, 50)), LinkHealth::Fair);
    }

    #[test]
    fn congestion_steps_n_down_then_asks_to_rehome() {
        let mut ladder = ListenerLadder::default();
        assert_eq!(ladder.speakers(), 3);
        let mut now_ms = 0;
        let mut steps = Vec::new();
        for _ in 0..4 {
            steps.push(ladder.report(LinkHealth::Congested, now_ms));
            now_ms += 500;
        }
        assert_eq!(
            steps,
            [
                LadderStep::Hold,
                LadderStep::Speakers(2),
                LadderStep::Hold,
                LadderStep::Speakers(1)
            ]
        );
        // At one speaker it waits ten seconds of congestion, then moves.
        let floor_from = now_ms;
        while now_ms < floor_from + REHOME_AFTER_MS {
            assert_eq!(
                ladder.report(LinkHealth::Congested, now_ms),
                LadderStep::Hold
            );
            now_ms += 500;
        }
        assert_eq!(
            ladder.report(LinkHealth::Congested, now_ms),
            LadderStep::Rehome
        );
        // A fair report in between starts the wait over.
        ladder.report(LinkHealth::Congested, now_ms);
        ladder.report(LinkHealth::Fair, now_ms + 9_000);
        assert_eq!(
            ladder.report(LinkHealth::Congested, now_ms + 9_500),
            LadderStep::Hold
        );
    }

    #[test]
    fn clean_reports_climb_one_step() {
        let mut ladder = ListenerLadder::default();
        for now_ms in [0, 500, 1_000, 1_500] {
            ladder.report(LinkHealth::Congested, now_ms);
        }
        assert_eq!(ladder.speakers(), 1);
        for _ in 0..5 {
            assert_eq!(ladder.report(LinkHealth::Clean, 2_000), LadderStep::Hold);
        }
        assert_eq!(
            ladder.report(LinkHealth::Clean, 2_000),
            LadderStep::Speakers(2)
        );
        for _ in 0..5 {
            ladder.report(LinkHealth::Clean, 2_000);
        }
        assert_eq!(
            ladder.report(LinkHealth::Clean, 2_000),
            LadderStep::Speakers(3)
        );
        // Never past three.
        for _ in 0..12 {
            assert_eq!(ladder.report(LinkHealth::Clean, 2_000), LadderStep::Hold);
        }
        assert_eq!(ladder.speakers(), VOICE_FORWARD_SPEAKERS);
    }
}
