use thiserror::Error;

use crate::MAX_JITTER_BUFFER_FRAMES;

pub const RECEIVER_REPORT_INTERVAL_MS: u16 = 500;
pub const MIN_BITRATE_BPS: u32 = 16_000;
pub const INITIAL_BITRATE_BPS: u32 = 24_000;
/// A direct (1:1) call's start: fullband speech's sweet spot (RFC 7587: 28-40 kbps), where a
/// Space's larger, forwarded calls keep [`INITIAL_BITRATE_BPS`] for the forwarders' egress.
/// It is the accept's signed `selected_bitrate_bps`, which both ends recompute: changing it
/// changes the accepted ring terms on the wire (ADR 0030, amendment 2026-12-03), so both ends
/// must run the same build.
pub const DIRECT_INITIAL_BITRATE_BPS: u32 = 40_000;
/// A direct call's local floor: congestion never takes it below this, so a 1:1 call never drops
/// to the narrowband sound of 16 kbps. Applied locally inside the negotiated range; the floor
/// itself is not sent.
pub const DIRECT_MIN_BITRATE_BPS: u32 = 32_000;
pub const MAX_BITRATE_BPS: u32 = 48_000;
pub const RECEIVER_REPORT_MAX_FRAMES: u16 = 25;
pub const RECEIVER_REPORT_MAX_JITTER_MS: u16 = 1_000;
pub const RECEIVER_REPORT_MAX_RTT_MS: u16 = 10_000;
const CONGESTED_REPORTS: u8 = 2;
const RECOVERY_REPORTS: u8 = 6;
/// Consecutive congested reports after which a receiver whose bitrate already
/// sits at the floor counts as exhausted: three more than the three it takes to
/// step from the 24 kbps default down to the 16 kbps floor.
const EXHAUSTED_REPORTS: u8 = 6;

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
        if self.queue_frames as usize > MAX_JITTER_BUFFER_FRAMES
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

#[derive(Debug)]
pub struct Adaptation {
    transport_epoch: u32,
    min_bitrate_bps: u32,
    max_bitrate_bps: u32,
    settings: EncoderSettings,
    congested_reports: u8,
    clean_reports: u8,
    last_highest_sequence: Option<u64>,
    previous_rtt_ms: Option<u16>,
}

impl Adaptation {
    pub fn new(transport_epoch: u32) -> Self {
        Self::negotiated(
            transport_epoch,
            INITIAL_BITRATE_BPS,
            MIN_BITRATE_BPS,
            MAX_BITRATE_BPS,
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
            last_highest_sequence: None,
            previous_rtt_ms: None,
        })
    }

    pub fn settings(&self) -> EncoderSettings {
        self.settings
    }

    /// Whether congestion persists with the bitrate already at its floor, so
    /// lowering it further cannot help this receiver.
    #[must_use]
    pub fn is_exhausted(&self) -> bool {
        self.settings.bitrate_bps == self.min_bitrate_bps
            && self.congested_reports >= EXHAUSTED_REPORTS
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
        let observed = u32::from(report.received_frames + report.lost_frames);
        let loss_percent = (u32::from(report.lost_frames) * 100).div_ceil(observed) as u8;
        let rtt_growth = self
            .previous_rtt_ms
            .map(|previous| report.rtt_ms.saturating_sub(previous))
            .unwrap_or(0);
        self.previous_rtt_ms = Some(report.rtt_ms);

        let congested = loss_percent >= 8
            || report.late_frames >= 2
            || report.send_pressure_drops > 0
            || report.jitter_ms >= 80
            || rtt_growth >= 50;
        if congested {
            self.clean_reports = 0;
            self.congested_reports = self.congested_reports.saturating_add(1);
            if self.congested_reports < CONGESTED_REPORTS {
                return Ok(AdaptationDecision::Hold(self.settings));
            }
            let previous = self.settings;
            self.settings.bitrate_bps = self
                .settings
                .bitrate_bps
                .saturating_sub(4_000)
                .max(self.min_bitrate_bps);
            self.settings.packet_loss_percent = loss_percent.clamp(5, 30);
            self.settings.fec = true;
            return Ok(decision(previous, self.settings));
        }

        let clean = loss_percent == 0
            && report.late_frames == 0
            && report.send_pressure_drops == 0
            && report.jitter_ms < 40;
        if !clean {
            self.congested_reports = 0;
            self.clean_reports = 0;
            return Ok(AdaptationDecision::Hold(self.settings));
        }

        self.congested_reports = 0;
        self.clean_reports = self.clean_reports.saturating_add(1);
        if self.clean_reports < RECOVERY_REPORTS {
            return Ok(AdaptationDecision::Hold(self.settings));
        }
        self.clean_reports = 0;
        let previous = self.settings;
        self.settings.bitrate_bps = (self.settings.bitrate_bps + 1_000).min(self.max_bitrate_bps);
        self.settings.packet_loss_percent = self.settings.packet_loss_percent.saturating_sub(1);
        if self.settings.packet_loss_percent == 0 {
            self.settings.fec = false;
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
