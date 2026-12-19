//! The microphone test's side of the audio worker (test round 1, T27): the
//! bridge that runs what the microphone hears through the same capture chain
//! a voice call uses -- AI noise suppression, echo cancellation, noise
//! suppression, AGC2, the high-pass filter and the voice gate -- reports its
//! level, and, when the user asks to hear themselves, plays the processed
//! capture straight back to the speaker. No network and no voice session are
//! involved, so the test works outside a call.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use hub_audio::{
    CaptureChain, CaptureMeter, MeterReading, SharedTuning, VoiceProcessingConfig,
    VoiceProcessingError, VoiceTuning,
};

use crate::{
    DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame, DesktopAudioWorkerError,
};

/// Most loopback frames waiting for the speaker, 100 ms: a stalled speaker
/// drops the oldest instead of delaying what the user hears of themselves.
const MAX_LOOPBACK_FRAMES: usize = 5;

/// What the owner of a microphone test and its bridge share: the tuning and
/// the loopback switch the owner sets while the test runs, the level the
/// bridge reports, and whether the bridge stopped.
#[derive(Debug)]
pub struct MicTestControls {
    tuning: SharedTuning,
    hearing: AtomicBool,
    meter: CaptureMeter,
    stopped: AtomicBool,
    played: AtomicU64,
    empty_polls: AtomicU64,
    discarded: AtomicU64,
    attenuated: AtomicU64,
}

impl MicTestControls {
    #[must_use]
    pub fn new(tuning: VoiceTuning, hearing: bool) -> Self {
        Self {
            tuning: SharedTuning::new(tuning),
            hearing: AtomicBool::new(hearing),
            meter: CaptureMeter::new(),
            stopped: AtomicBool::new(false),
            played: AtomicU64::new(0),
            empty_polls: AtomicU64::new(0),
            discarded: AtomicU64::new(0),
            attenuated: AtomicU64::new(0),
        }
    }

    /// Retunes the test's capture chain from its next frame on.
    pub fn set_tuning(&self, tuning: VoiceTuning) {
        self.tuning.set(tuning);
    }

    /// Starts or stops playing the processed capture back to the speaker.
    pub fn set_hearing(&self, hearing: bool) {
        self.hearing.store(hearing, Ordering::Release);
    }

    /// What the level was since the last look (see
    /// [`CaptureMeter::read`]).
    pub fn read_level(&self) -> MeterReading {
        // Read on the UI meter task, never log on the audio thread.
        let played = self.played.load(Ordering::Relaxed);
        if played >= 25 {
            tracing::info!(
                played = self.played.swap(0, Ordering::Relaxed),
                empty_worker_polls = self.empty_polls.swap(0, Ordering::Relaxed),
                discarded = self.discarded.swap(0, Ordering::Relaxed),
                attenuated = self.attenuated.swap(0, Ordering::Relaxed),
                "media: microphone monitor"
            );
        }
        self.meter.read()
    }

    /// Whether the bridge stopped: its worker failed, or the chain did.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

/// The microphone test as the audio worker's bridge (see the module doc).
pub struct MicTestBridge {
    controls: Arc<MicTestControls>,
    chain: CaptureChain,
    loopback: VecDeque<Vec<i16>>,
}

impl MicTestBridge {
    /// A bridge running a voice call's capture chain at the controls'
    /// tuning.
    pub fn new(controls: Arc<MicTestControls>) -> Result<Self, VoiceProcessingError> {
        Self::with_processing(controls, VoiceProcessingConfig::default())
    }

    fn with_processing(
        controls: Arc<MicTestControls>,
        processing: VoiceProcessingConfig,
    ) -> Result<Self, VoiceProcessingError> {
        let tuning = controls.tuning.get();
        let mut chain = CaptureChain::new(VoiceProcessingConfig {
            ai_noise_suppression: tuning.ai_noise_suppression,
            ..processing
        })?;
        chain.set_tuning(tuning)?;
        Ok(Self {
            controls,
            chain,
            loopback: VecDeque::with_capacity(MAX_LOOPBACK_FRAMES),
        })
    }

    /// Runs one 20 ms capture frame through the chain: its level goes to the
    /// controls' meter, and, while the user hears themselves, the processed
    /// frame waits for the speaker. `false` when the chain refused the frame,
    /// which stops the bridge.
    fn process_frame(&mut self, mut pcm: Vec<i16>, discontinuous: bool) -> bool {
        let tuning = self.controls.tuning.get();
        if tuning != self.chain.tuning() && self.chain.set_tuning(tuning).is_err() {
            self.stop();
            return false;
        }
        let Ok(processed) = self.chain.process(&pcm, discontinuous) else {
            self.stop();
            return false;
        };
        self.controls.meter.record(processed.level, processed.open);
        if self.controls.hearing.load(Ordering::Acquire) {
            if self.loopback.len() == MAX_LOOPBACK_FRAMES {
                self.loopback.pop_front();
                self.controls.discarded.fetch_add(1, Ordering::Relaxed);
            }
            // Count open-gate frames losing over 30 dB between input and monitor.
            let energy = |samples: &[i16]| {
                samples
                    .iter()
                    .map(|&sample| i64::from(sample) * i64::from(sample))
                    .sum::<i64>()
            };
            if processed.open && energy(&pcm) > 1000 * energy(&processed.pcm) {
                self.controls.attenuated.fetch_add(1, Ordering::Relaxed);
            }
            pcm.copy_from_slice(&processed.pcm);
            self.loopback.push_back(pcm);
        } else {
            self.loopback.clear();
        }
        true
    }

    fn stop(&self) {
        self.controls.stopped.store(true, Ordering::Release);
    }
}

impl DesktopAudioBridge for MicTestBridge {
    fn is_muted(&self) -> bool {
        false
    }

    fn is_stopped(&self) -> bool {
        self.controls.is_stopped()
    }

    /// The test's devices failed: the test stops, and its owner reports it.
    fn fail(&mut self, _error: &DesktopAudioWorkerError) {
        self.stop();
    }

    fn submit_capture(&mut self, frame: DesktopAudioCaptureFrame) -> bool {
        let (pcm, _, discontinuous) = frame.into_parts();
        self.process_frame(pcm, discontinuous)
    }

    fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
        let Some(pcm) = self.loopback.pop_front() else {
            if self.controls.hearing.load(Ordering::Relaxed) {
                self.controls.empty_polls.fetch_add(1, Ordering::Relaxed);
            }
            return None;
        };
        // This is local sidetone. Supplying it as a remote reference makes the
        // canceller adapt to the very voice the user is trying to monitor.
        self.controls.played.fetch_add(1, Ordering::Relaxed);
        DesktopAudioPlayoutFrame::new(pcm).ok()
    }
}

#[cfg(test)]
mod tests {
    use hub_audio::FRAME_SAMPLES_PER_CHANNEL;

    use super::*;

    /// A 500 Hz tone about -15 dB below full scale: level 0.75.
    fn loud() -> Vec<i16> {
        (0..FRAME_SAMPLES_PER_CHANNEL)
            .map(|sample| {
                let phase = std::f32::consts::TAU * 500.0 * sample as f32 / 48_000.0;
                (phase.sin() * 8_000.0) as i16
            })
            .collect()
    }

    /// No AI noise suppression: the tone is no voice for RNNoise to keep.
    fn plain_tuning(gate_sensitivity: u8) -> VoiceTuning {
        VoiceTuning {
            ai_noise_suppression: false,
            gate_sensitivity,
        }
    }

    /// A bridge whose chain has no stage but the gate, so the tone reaches
    /// the meter and the speaker as it is.
    fn bridge(tuning: VoiceTuning, hearing: bool) -> (Arc<MicTestControls>, MicTestBridge) {
        let controls = Arc::new(MicTestControls::new(tuning, hearing));
        let processing = VoiceProcessingConfig {
            echo_cancellation: false,
            noise_suppression: None,
            ai_noise_suppression: false,
            automatic_gain_control: false,
            high_pass_filter: false,
        };
        let bridge = MicTestBridge::with_processing(Arc::clone(&controls), processing).unwrap();
        (controls, bridge)
    }

    #[test]
    fn monitor_matches_the_same_capture_without_a_far_end() {
        let controls = Arc::new(MicTestControls::new(plain_tuning(0), true));
        let mut monitor = MicTestBridge::new(Arc::clone(&controls)).unwrap();
        let mut reference = CaptureChain::new(VoiceProcessingConfig {
            ai_noise_suppression: false,
            ..VoiceProcessingConfig::default()
        })
        .unwrap();
        reference.set_tuning(plain_tuning(0)).unwrap();
        let frame = loud();
        let mut peak_error = 0;
        let mut energy = 0_i64;
        for tick in 0..150 {
            let expected = reference.process(&frame, tick == 0).unwrap();
            assert!(monitor.process_frame(frame.clone(), tick == 0));
            let played = monitor.try_next_playout().unwrap();
            for (&sample, &target) in played.pcm().iter().zip(expected.pcm.iter()) {
                peak_error = peak_error.max((i32::from(sample) - i32::from(target)).abs());
                energy += i64::from(sample) * i64::from(sample);
            }
        }
        assert!(energy > 0);
        assert_eq!(peak_error, 0);
        assert_eq!(controls.discarded.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_test_reports_its_level_and_plays_nothing_back_unless_asked() {
        let (controls, mut bridge) = bridge(plain_tuning(0), false);
        assert_eq!(controls.read_level(), MeterReading::default());

        assert!(bridge.process_frame(loud(), false));
        let reading = controls.read_level();
        assert!((0.7..0.8).contains(&reading.level), "{}", reading.level);
        assert!(reading.open);
        assert!(bridge.try_next_playout().is_none(), "no loopback unasked");
        assert!(!bridge.is_muted());
        assert!(!bridge.is_stopped());
    }

    #[test]
    fn hearing_plays_the_processed_capture_back_in_order_and_bounded() {
        let (controls, mut bridge) = bridge(plain_tuning(0), true);
        let frame = loud();
        // The gate fades its first frame in; the frames after it play as captured.
        assert!(bridge.process_frame(frame.clone(), false));
        assert!(bridge.try_next_playout().is_some());
        for _ in 0..MAX_LOOPBACK_FRAMES + 3 {
            assert!(bridge.process_frame(frame.clone(), false));
        }
        let mut played = 0;
        while let Some(playout) = bridge.try_next_playout() {
            assert_eq!(playout.pcm(), frame.as_slice(), "the capture, processed");
            played += 1;
        }
        assert_eq!(
            played, MAX_LOOPBACK_FRAMES,
            "the oldest frames were dropped"
        );
        assert_eq!(controls.discarded.load(Ordering::Relaxed), 3);
        assert_eq!(controls.empty_polls.load(Ordering::Relaxed), 1);

        // Switched off while frames wait: the queue is dropped with the next frame.
        assert!(bridge.process_frame(frame.clone(), false));
        controls.set_hearing(false);
        assert!(bridge.process_frame(frame.clone(), false));
        assert!(bridge.try_next_playout().is_none());
    }

    #[test]
    fn the_gate_shapes_what_the_user_hears_of_themselves() {
        let (controls, mut bridge) = bridge(plain_tuning(0), true);
        controls.set_tuning(plain_tuning(100));
        assert!(bridge.process_frame(loud(), false));
        let reading = controls.read_level();
        assert!(!reading.open, "the tone is below the top of the scale");
        assert!(reading.level > 0.7, "the meter still reads it");
        let playout = bridge.try_next_playout().expect("a frame is queued");
        assert!(
            playout.pcm().iter().all(|sample| *sample == 0),
            "others would hear silence, and so does the user"
        );
    }

    #[test]
    fn a_frame_the_chain_refuses_stops_the_bridge() {
        let (controls, mut bridge) = bridge(plain_tuning(0), false);
        assert!(!bridge.process_frame(loud()[1..].to_vec(), false));
        assert!(bridge.is_stopped());
        assert!(controls.is_stopped());
    }

    #[test]
    fn a_failed_worker_stops_the_bridge() {
        let (controls, mut bridge) = bridge(plain_tuning(0), false);
        bridge.fail(&DesktopAudioWorkerError::Panicked);
        assert!(controls.is_stopped());
    }
}
