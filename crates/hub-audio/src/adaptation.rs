use thiserror::Error;

pub const RECEIVER_REPORT_INTERVAL_MS: u16 = 500;
pub const MIN_BITRATE_BPS: u32 = 16_000;
/// A Space call's start: 32 kbit/s keeps Opus fullband even with FEC on (at 24 kbit/s FEC
/// narrows it to super-wideband), within what a large call's forwarders can carry.
pub const INITIAL_BITRATE_BPS: u32 = 32_000;
/// A Space call's ceiling, the forwarders' egress budget (ADR 0058).
pub const SPACE_MAX_BITRATE_BPS: u32 = 48_000;
/// A direct (1:1) call's start and ceiling: Discord's default voice rate, fullband with room
/// for in-band FEC, and the previous frame again as redundancy (RED).
pub const DIRECT_INITIAL_BITRATE_BPS: u32 = 64_000;
pub const DIRECT_MAX_BITRATE_BPS: u32 = 64_000;
/// A direct call's floor while it carries redundancy (RED).
pub const DIRECT_MIN_BITRATE_BPS: u32 = 48_000;
/// A direct call's robust floor (the plan's robust mode, as Signal's 32 kbit/s): the floor a 1:1
/// call that stays congested at [`DIRECT_MIN_BITRATE_BPS`] with its redundancy already shed
/// falls back to. Opus stays fullband here even with FEC on.
pub const DIRECT_ROBUST_MIN_BITRATE_BPS: u32 = 32_000;
/// The most any call may run at (`hub_core::limits::AUDIO_MAX_BITRATE_BPS`).
pub const MAX_BITRATE_BPS: u32 = 96_000;
pub const RECEIVER_REPORT_MAX_FRAMES: u16 = 25;
pub const RECEIVER_REPORT_MAX_JITTER_MS: u16 = 1_000;
pub const RECEIVER_REPORT_MAX_RTT_MS: u16 = 10_000;
/// The most frames a receiver report says the receiver's playout holds, 500 ms: above a voice
/// NetEq's 300 ms delay cap, so a burst's backlog is still reported as it is.
pub const RECEIVER_REPORT_MAX_QUEUE_FRAMES: u8 = 25;
/// Loss at or above this share of a report's frames is congestion.
const CONGESTION_LOSS_PERCENT: u8 = 8;
const CONGESTED_REPORTS: u8 = 2;
/// Clean reports (no congestion) before each step back up: one second.
const RECOVERY_REPORTS: u8 = 2;
/// One step of the bitrate, down or up.
const BITRATE_STEP_BPS: u32 = 4_000;
/// Reports in-band FEC stays on after the last lost frame: five seconds.
const FEC_HOLD_REPORTS: u8 = 10;
/// Consecutive congested reports after which a receiver whose bitrate already
/// sits at the floor counts as exhausted, or, on a call that sheds load, sheds
/// its next step.
const EXHAUSTED_REPORTS: u8 = 6;
/// Clean reports in a row, with the bitrate back above the robust floor, before
/// a call that shed its redundancy carries it again: five seconds.
const REDUNDANCY_RESTORE_REPORTS: u8 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiverReport {
    pub transport_epoch: u32,
    pub highest_sequence: u64,
    pub received_frames: u16,
    pub lost_frames: u16,
    pub late_frames: u16,
    pub jitter_ms: u16,
    pub queue_frames: u8,
    pub send_pressure_drops: u16,
    pub rtt_ms: u16,
    pub interval_ms: u16,
}

impl ReceiverReport {
    pub fn validate(self, transport_epoch: u32) -> Result<(), AdaptationError> {
        if self.transport_epoch != transport_epoch {
            return Err(AdaptationError::WrongTransportEpoch);
        }
        if self.interval_ms != RECEIVER_REPORT_INTERVAL_MS {
            return Err(AdaptationError::InvalidInterval);
        }
        let observed = self
            .received_frames
            .checked_add(self.lost_frames)
            .ok_or(AdaptationError::UnboundedCounts)?;
        if observed == 0
            || observed > RECEIVER_REPORT_MAX_FRAMES
            || self.late_frames > observed
            || self.send_pressure_drops > RECEIVER_REPORT_MAX_FRAMES
        {
            return Err(AdaptationError::UnboundedCounts);
        }
        if self.queue_frames > RECEIVER_REPORT_MAX_QUEUE_FRAMES
            || self.jitter_ms > RECEIVER_REPORT_MAX_JITTER_MS
            || self.rtt_ms > RECEIVER_REPORT_MAX_RTT_MS
        {
            return Err(AdaptationError::UnboundedObservation);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncoderSettings {
    pub bitrate_bps: u32,
    pub fec: bool,
    pub packet_loss_percent: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdaptationDecision {
    Hold(EncoderSettings),
    Changed(EncoderSettings),
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum AdaptationError {
    #[error("negotiated live-audio adaptation profile is invalid")]
    InvalidProfile,
    #[error("receiver report belongs to a different transport epoch")]
    WrongTransportEpoch,
    #[error("receiver report interval must be 500 ms")]
    InvalidInterval,
    #[error("receiver report frame counts exceed aggregate bounds")]
    UnboundedCounts,
    #[error("receiver report observation exceeds resource bounds")]
    UnboundedObservation,
    #[error("receiver report does not advance its aggregate sequence")]
    StaleReport,
}

/// One receiver's bitrate and FEC, from its reports.
///
/// Only what the network loses lowers the bitrate: loss of
/// `CONGESTION_LOSS_PERCENT` or more, or the sender's own send pressure, two
/// reports running, steps it down `BITRATE_STEP_BPS`. Jitter, late frames and a
/// growing round trip never do: NetEq at the receiver widens its delay for
/// them, and a lower bitrate would only make the voice worse. Every second
/// without congestion steps the bitrate back up. Any real loss turns in-band
/// FEC on with the measured loss as Opus's hint, and FEC stays on
/// `FEC_HOLD_REPORTS` after the last loss; with no loss it is off.
///
/// A direct call that carries every frame twice (RED) can shed load beyond its
/// floor ([`Self::set_shedding`]): congested at the floor for
/// `EXHAUSTED_REPORTS`, it first stops carrying redundancy, which halves its
/// audio payload, and, still congested at the floor as long again, lowers its
/// floor to the robust one. Climbing back to the normal floor restores it, and
/// `REDUNDANCY_RESTORE_REPORTS` clean reports in a row bring redundancy back.
#[derive(Debug)]
pub struct Adaptation {
    transport_epoch: u32,
    min_bitrate_bps: u32,
    max_bitrate_bps: u32,
    settings: EncoderSettings,
    congested_reports: u8,
    clean_reports: u8,
    reports_since_loss: u8,
    last_highest_sequence: Option<u64>,
    shedding: Option<Shedding>,
}

/// Where a call that sheds load stands (see [`Adaptation`]).
#[derive(Clone, Copy, Debug)]
struct Shedding {
    robust_min_bitrate_bps: u32,
    /// Whether the call may carry redundancy now.
    redundancy: bool,
    /// Whether the floor is the robust one now.
    robust: bool,
    clean_streak: u8,
}

impl Adaptation {
    pub fn new(transport_epoch: u32) -> Self {
        Self::negotiated(
            transport_epoch,
            INITIAL_BITRATE_BPS,
            MIN_BITRATE_BPS,
            SPACE_MAX_BITRATE_BPS,
        )
        .expect("default live-audio adaptation profile is valid")
    }

    pub fn negotiated(
        transport_epoch: u32,
        initial_bitrate_bps: u32,
        min_bitrate_bps: u32,
        max_bitrate_bps: u32,
    ) -> Result<Self, AdaptationError> {
        if transport_epoch == 0
            || min_bitrate_bps < MIN_BITRATE_BPS
            || max_bitrate_bps > MAX_BITRATE_BPS
            || min_bitrate_bps > initial_bitrate_bps
            || initial_bitrate_bps > max_bitrate_bps
        {
            return Err(AdaptationError::InvalidProfile);
        }
        Ok(Self {
            transport_epoch,
            min_bitrate_bps,
            max_bitrate_bps,
            settings: EncoderSettings {
                bitrate_bps: initial_bitrate_bps,
                fec: false,
                packet_loss_percent: 0,
            },
            congested_reports: 0,
            clean_reports: 0,
            reports_since_loss: FEC_HOLD_REPORTS,
            last_highest_sequence: None,
            shedding: None,
        })
    }

    /// Lets this receiver's call shed load beyond its floor, as a direct call
    /// carrying redundancy does: first the redundancy, then the floor down to
    /// `robust_min_bitrate_bps` (see [`Adaptation`]). `None` sheds nothing.
    pub fn set_shedding(
        &mut self,
        robust_min_bitrate_bps: Option<u32>,
    ) -> Result<(), AdaptationError> {
        self.shedding = match robust_min_bitrate_bps {
            None => None,
            Some(robust) if (MIN_BITRATE_BPS..=self.min_bitrate_bps).contains(&robust) => {
                Some(Shedding {
                    robust_min_bitrate_bps: robust,
                    redundancy: true,
                    robust: false,
                    clean_streak: 0,
                })
            }
            Some(_) => return Err(AdaptationError::InvalidProfile),
        };
        Ok(())
    }

    /// Whether this receiver lets the call carry redundancy now: `false` once
    /// it shed it.
    #[must_use]
    pub fn allows_redundancy(&self) -> bool {
        self.shedding.is_none_or(|shedding| shedding.redundancy)
    }

    /// The lowest the bitrate may go now: the floor, or the robust floor once
    /// the call shed down to it.
    #[must_use]
    pub fn floor_bps(&self) -> u32 {
        match self.shedding {
            Some(shedding) if shedding.robust => shedding.robust_min_bitrate_bps,
            _ => self.min_bitrate_bps,
        }
    }

    pub fn settings(&self) -> EncoderSettings {
        self.settings
    }

    /// Whether congestion persists with the bitrate already at its floor and
    /// nothing left to shed, so lowering it further cannot help this receiver.
    #[must_use]
    pub fn is_exhausted(&self) -> bool {
        self.settings.bitrate_bps == self.floor_bps()
            && self.congested_reports >= EXHAUSTED_REPORTS
            && self
                .shedding
                .is_none_or(|shedding| !shedding.redundancy && shedding.robust)
    }

    pub fn update(
        &mut self,
        report: ReceiverReport,
    ) -> Result<AdaptationDecision, AdaptationError> {
        report.validate(self.transport_epoch)?;
        if self
            .last_highest_sequence
            .is_some_and(|previous| report.highest_sequence <= previous)
        {
            return Err(AdaptationError::StaleReport);
        }
        self.last_highest_sequence = Some(report.highest_sequence);
        let previous = self.settings;
        let observed = u32::from(report.received_frames + report.lost_frames);
        let loss_percent = (u32::from(report.lost_frames) * 100).div_ceil(observed) as u8;

        // In-band FEC follows real loss alone, with the loss as Opus's hint.
        if report.lost_frames > 0 {
            self.reports_since_loss = 0;
            self.settings.fec = true;
            // A burst raises the hint at once; it falls back a point a report.
            self.settings.packet_loss_percent = loss_percent
                .max(self.settings.packet_loss_percent.saturating_sub(1))
                .clamp(1, 30);
        } else {
            self.reports_since_loss = self.reports_since_loss.saturating_add(1);
            if self.reports_since_loss >= FEC_HOLD_REPORTS {
                self.settings.fec = false;
                self.settings.packet_loss_percent = 0;
            } else if self.settings.fec {
                self.settings.packet_loss_percent =
                    self.settings.packet_loss_percent.saturating_sub(1).max(1);
            }
        }

        let congested = loss_percent >= CONGESTION_LOSS_PERCENT || report.send_pressure_drops > 0;
        if congested {
            self.clean_reports = 0;
            self.congested_reports = self.congested_reports.saturating_add(1);
            let floor = self.floor_bps();
            if self.congested_reports >= CONGESTED_REPORTS {
                self.settings.bitrate_bps = self
                    .settings
                    .bitrate_bps
                    .saturating_sub(BITRATE_STEP_BPS)
                    .max(floor);
            }
            if let Some(shedding) = &mut self.shedding {
                shedding.clean_streak = 0;
                if self.settings.bitrate_bps == floor && self.congested_reports >= EXHAUSTED_REPORTS
                {
                    if shedding.redundancy {
                        shedding.redundancy = false;
                        self.congested_reports = 0;
                    } else if !shedding.robust {
                        shedding.robust = true;
                        self.congested_reports = 0;
                    }
                }
            }
            return Ok(decision(previous, self.settings));
        }

        self.congested_reports = 0;
        self.clean_reports = self.clean_reports.saturating_add(1);
        if self.clean_reports >= RECOVERY_REPORTS {
            self.clean_reports = 0;
            self.settings.bitrate_bps = self
                .settings
                .bitrate_bps
                .saturating_add(BITRATE_STEP_BPS)
                .min(self.max_bitrate_bps);
        }
        if let Some(shedding) = &mut self.shedding {
            shedding.clean_streak = shedding.clean_streak.saturating_add(1);
            if shedding.robust && self.settings.bitrate_bps >= self.min_bitrate_bps {
                shedding.robust = false;
            }
            if !shedding.redundancy
                && !shedding.robust
                && shedding.clean_streak >= REDUNDANCY_RESTORE_REPORTS
            {
                shedding.redundancy = true;
            }
        }
        Ok(decision(previous, self.settings))
    }
}

fn decision(previous: EncoderSettings, current: EncoderSettings) -> AdaptationDecision {
    if previous == current {
        AdaptationDecision::Hold(current)
    } else {
        AdaptationDecision::Changed(current)
    }
}
