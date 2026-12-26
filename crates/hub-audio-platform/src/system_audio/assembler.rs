//! Cutting what a capture delivers into the 20 ms frames of a share's sound
//! (see the parent module), for Windows's loopback and macOS's tap alike.

use hub_audio::{STREAM_AUDIO_CHANNELS, STREAM_AUDIO_FRAME_SAMPLES};

use super::{SystemAudioFrame, SystemAudioSink};

/// The sample rate the capture asks for, which the share's sound is.
const SAMPLE_RATE_HZ: u64 = 48_000;
/// How far a packet may start from where the last one ended and still
/// follow on from it.
const GAP_TOLERANCE_US: u64 = 5_000;

/// Cuts what a capture delivers -- packets of any length, each at its
/// capture time -- into 20 ms frames on the capture's clock. A packet that
/// does not follow on from the last one, the capture having paused, ends
/// the frame under way, filled up with silence, and starts the next frame at
/// its own time. Less than one frame ever waits.
#[derive(Debug)]
pub(crate) struct FrameAssembler {
    /// Samples in a frame, both channels.
    frame_samples: usize,
    pending: Vec<i16>,
    /// The capture time of the frame under way.
    start_us: u64,
    /// Where the last packet ended, on the capture's clock.
    next_us: Option<u64>,
}

impl Default for FrameAssembler {
    fn default() -> Self {
        Self::of(STREAM_AUDIO_FRAME_SAMPLES)
    }
}

impl FrameAssembler {
    /// Cuts frames of `frame_samples` samples, both channels counted, instead of 20 ms.
    pub(crate) const fn of(frame_samples: usize) -> Self {
        Self {
            frame_samples,
            pending: Vec::new(),
            start_us: 0,
            next_us: None,
        }
    }

    /// Where the last packet ended, if one came (the Windows loopback's).
    #[cfg(any(target_os = "windows", test))]
    pub(crate) const fn expected_us(&self) -> Option<u64> {
        self.next_us
    }

    /// Takes `samples`, interleaved stereo, captured from `at_us` on, and
    /// hands every frame they complete to `sink`. `false` once the sink
    /// refused one.
    pub(crate) fn push(
        &mut self,
        samples: &[i16],
        at_us: u64,
        sink: &mut dyn SystemAudioSink,
    ) -> bool {
        let follows = self
            .next_us
            .is_some_and(|next| next.abs_diff(at_us) <= GAP_TOLERANCE_US);
        if !follows {
            if !self.flush(sink) {
                return false;
            }
            self.start_us = at_us.max(1);
        }
        let frames = u64::try_from(samples.len() / STREAM_AUDIO_CHANNELS).unwrap_or(u64::MAX);
        let duration_us = frames.saturating_mul(1_000_000) / SAMPLE_RATE_HZ;
        self.next_us = Some(at_us.saturating_add(duration_us));
        for chunk in samples.chunks(STREAM_AUDIO_FRAME_SAMPLES) {
            self.pending.extend_from_slice(chunk);
            while self.pending.len() >= self.frame_samples {
                let pcm: Vec<i16> = self.pending.drain(..self.frame_samples).collect();
                if !self.emit(pcm, sink) {
                    return false;
                }
            }
        }
        true
    }

    /// Ends the frame under way, filled up with silence.
    fn flush(&mut self, sink: &mut dyn SystemAudioSink) -> bool {
        if self.pending.is_empty() {
            return true;
        }
        let mut pcm = std::mem::take(&mut self.pending);
        pcm.resize(self.frame_samples, 0);
        self.emit(pcm, sink)
    }

    fn emit(&mut self, pcm: Vec<i16>, sink: &mut dyn SystemAudioSink) -> bool {
        let frames = u64::try_from(pcm.len() / STREAM_AUDIO_CHANNELS).unwrap_or(u64::MAX);
        let frame = SystemAudioFrame {
            pcm,
            capture_timestamp_us: self.start_us,
        };
        // The capture clock's step from one frame to the next.
        self.start_us = self
            .start_us
            .saturating_add(frames.saturating_mul(1_000_000) / SAMPLE_RATE_HZ);
        sink.frame(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `frames` frames of interleaved stereo, every sample `value`.
    fn packet(frames: usize, value: i16) -> Vec<i16> {
        vec![value; frames * STREAM_AUDIO_CHANNELS]
    }

    /// A sink that keeps every frame.
    struct Recorder(Vec<SystemAudioFrame>);

    impl SystemAudioSink for Recorder {
        fn frame(&mut self, frame: SystemAudioFrame) -> bool {
            self.0.push(frame);
            true
        }
    }

    fn recorder() -> Recorder {
        Recorder(Vec::new())
    }

    #[test]
    fn ten_ms_packets_make_20_ms_frames_on_the_capture_clock() {
        let mut assembler = FrameAssembler::default();
        let mut sink = recorder();
        let start = 1_000_000;
        for index in 0..6_u64 {
            let at = start + index * 10_000;
            assert!(assembler.push(&packet(480, 1), at, &mut sink));
        }
        let times: Vec<u64> = sink
            .0
            .iter()
            .map(|frame| frame.capture_timestamp_us)
            .collect();
        assert_eq!(times, [start, start + 20_000, start + 40_000]);
        assert!(sink.0.iter().all(|frame| frame.pcm.len() == 1_920));
        assert_eq!(assembler.expected_us(), Some(start + 60_000));
    }

    #[test]
    fn a_pause_ends_the_frame_under_way_with_silence_and_the_next_starts_at_its_time() {
        let mut assembler = FrameAssembler::default();
        let mut sink = recorder();
        assert!(assembler.push(&packet(1_200, 7), 500_000, &mut sink));
        // Nothing for a second: the capture paused.
        assert!(assembler.push(&packet(960, 9), 1_525_000, &mut sink));
        let frames = &sink.0;
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].capture_timestamp_us, 500_000);
        // 240 frames of sound, then 720 of silence.
        assert_eq!(frames[1].capture_timestamp_us, 520_000);
        assert!(frames[1].pcm[..480].iter().all(|sample| *sample == 7));
        assert!(frames[1].pcm[480..].iter().all(|sample| *sample == 0));
        assert_eq!(frames[2].capture_timestamp_us, 1_525_000);
        assert!(frames[2].pcm.iter().all(|sample| *sample == 9));
    }

    #[test]
    fn a_packet_a_little_early_or_late_still_follows_on() {
        let mut assembler = FrameAssembler::default();
        let mut sink = recorder();
        assert!(assembler.push(&packet(480, 1), 1_000, &mut sink));
        assert!(assembler.push(&packet(480, 1), 1_000 + 10_000 + 3_000, &mut sink));
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].capture_timestamp_us, 1_000);
        assert!(sink.0[0].pcm.iter().all(|sample| *sample == 1));
    }

    #[test]
    fn a_sink_that_refuses_stops_the_assembler_and_nothing_waits_past_a_frame() {
        let mut assembler = FrameAssembler::default();
        let mut refusing = |_frame: SystemAudioFrame| false;
        assert!(!assembler.push(&packet(960 * 3, 1), 1, &mut refusing));
        assert!(assembler.pending.len() < STREAM_AUDIO_FRAME_SAMPLES);
    }

    #[test]
    fn a_frame_never_carries_time_zero() {
        let mut assembler = FrameAssembler::default();
        let mut sink = recorder();
        assert!(assembler.push(&packet(960, 1), 0, &mut sink));
        assert_eq!(sink.0[0].capture_timestamp_us, 1);
    }
}
