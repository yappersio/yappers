use crate::{
    Adaptation, AdaptationDecision, AdaptationError, DecodedPlayout, EncoderSettings, FLAG_FEC,
    JitterPush, LiveCodecError, LiveEncoder, LivePlayoutEngine, LivePlayoutError, MediaBinding,
    MediaDatagram, PlayoutSource, ReceiverReport,
};

pub struct LiveMediaEngine {
    binding: MediaBinding,
    encoder: LiveEncoder,
    playout: LivePlayoutEngine,
    adaptation: Adaptation,
    next_sequence: u64,
    report_received: u16,
    report_lost: u16,
    report_late: u16,
    report_highest_sequence: u64,
}

impl LiveMediaEngine {
    pub fn new(
        binding: MediaBinding,
        selected_bitrate_bps: u32,
        min_bitrate_bps: u32,
        max_bitrate_bps: u32,
    ) -> Result<Self, LiveMediaEngineError> {
        binding.validate()?;
        let settings = EncoderSettings {
            bitrate_bps: selected_bitrate_bps,
            fec: false,
            packet_loss_percent: 0,
        };
        Ok(Self {
            binding,
            encoder: LiveEncoder::new(settings)?,
            playout: LivePlayoutEngine::new(binding)?,
            adaptation: Adaptation::negotiated(
                binding.transport_epoch,
                selected_bitrate_bps,
                min_bitrate_bps,
                max_bitrate_bps,
            )?,
            next_sequence: 1,
            report_received: 0,
            report_lost: 0,
            report_late: 0,
            report_highest_sequence: 0,
        })
    }

    pub fn encode_capture(
        &mut self,
        pcm: &[i16],
        capture_timestamp_us: u64,
        discontinuous: bool,
    ) -> Result<MediaDatagram, LiveMediaEngineError> {
        if capture_timestamp_us == 0 {
            return Err(LiveMediaEngineError::CaptureTimestamp);
        }
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(LiveMediaEngineError::SequenceExhausted)?;
        let mut flags = if self.encoder.settings().fec {
            FLAG_FEC
        } else {
            0
        };
        if discontinuous {
            flags |= crate::FLAG_DISCONTINUOUS;
        }
        let frame = MediaDatagram {
            binding: self.binding,
            flags,
            sequence,
            capture_timestamp_us,
            payload: self.encoder.encode(pcm)?,
        };
        frame.validate()?;
        Ok(frame)
    }

    pub fn ingest(
        &mut self,
        frame: MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<JitterPush, LiveMediaEngineError> {
        let push = self.playout.push_at(frame, arrival_timestamp_us)?;
        if push == JitterPush::Late {
            self.report_late = self.report_late.saturating_add(1);
        }
        Ok(push)
    }

    pub fn playout(&mut self) -> Result<DecodedPlayout, LiveMediaEngineError> {
        let playout = self.playout.pop()?;
        if let DecodedPlayout::Frame {
            sequence, source, ..
        } = &playout
        {
            self.report_highest_sequence = self.report_highest_sequence.max(*sequence);
            let observed = self.report_received.saturating_add(self.report_lost);
            if observed < crate::adaptation::MAX_REPORT_FRAMES {
                if *source == PlayoutSource::Packet {
                    self.report_received += 1;
                } else {
                    self.report_lost += 1;
                }
            }
        }
        Ok(playout)
    }

    pub fn take_receiver_report(
        &mut self,
        send_pressure_drops: u16,
        rtt_ms: u16,
    ) -> Option<ReceiverReport> {
        let observed = self.report_received.saturating_add(self.report_lost);
        if observed == 0 || self.report_highest_sequence == 0 {
            return None;
        }
        let report = ReceiverReport {
            transport_epoch: self.binding.transport_epoch,
            highest_sequence: self.report_highest_sequence,
            received_frames: self.report_received,
            lost_frames: self.report_lost,
            late_frames: self.report_late.min(observed),
            jitter_ms: u16::try_from(self.playout.interarrival_jitter_us().div_ceil(1_000))
                .unwrap_or(u16::MAX)
                .min(crate::adaptation::MAX_REPORT_JITTER_MS),
            queue_frames: u8::try_from(self.playout.queued_frames()).unwrap_or(u8::MAX),
            send_pressure_drops: send_pressure_drops.min(crate::adaptation::MAX_REPORT_FRAMES),
            rtt_ms: rtt_ms.min(crate::adaptation::MAX_REPORT_RTT_MS),
            interval_ms: crate::RECEIVER_REPORT_INTERVAL_MS,
        };
        self.report_received = 0;
        self.report_lost = 0;
        self.report_late = 0;
        Some(report)
    }

    pub fn apply_receiver_report(
        &mut self,
        report: ReceiverReport,
    ) -> Result<AdaptationDecision, LiveMediaEngineError> {
        let decision = self.adaptation.update(report)?;
        if let AdaptationDecision::Changed(settings) = decision {
            self.encoder.apply_settings(settings)?;
        }
        Ok(decision)
    }

    #[must_use]
    pub const fn encoder_settings(&self) -> EncoderSettings {
        self.encoder.settings()
    }

    #[must_use]
    pub const fn binding(&self) -> MediaBinding {
        self.binding
    }
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum LiveMediaEngineError {
    #[error("live media capture timestamp cannot be zero")]
    CaptureTimestamp,
    #[error("live media sequence exhausted")]
    SequenceExhausted,
    #[error(transparent)]
    Media(#[from] crate::MediaDatagramError),
    #[error(transparent)]
    Codec(#[from] LiveCodecError),
    #[error(transparent)]
    Playout(#[from] LivePlayoutError),
    #[error(transparent)]
    Adaptation(#[from] AdaptationError),
}
