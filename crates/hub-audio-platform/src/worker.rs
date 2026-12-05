use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, FRAME_TIMESTAMP_STEP_US};

use crate::{
    AudioCallbackReport, AudioFailureDetail, AudioPipelineError, AudioPlatformError,
    AudioStreamFault, DesktopAudioPipeline, DesktopAudioStreams, SelectedAudioDevices,
};

/// The worker's native-device seam; CPAL desktop and Android voice-communication share all DSP.
pub trait AudioWorkerStreams: Send + 'static {
    fn start(&self) -> Result<(), AudioPlatformError>;
    fn pause(&self) -> Result<(), AudioPlatformError>;
    fn selected_devices(&self) -> &SelectedAudioDevices;
    fn drain_capture(&self, maximum: usize) -> Vec<f32>;
    fn queue_playback(&self, samples: &[f32]) -> usize;
    fn playback_queued(&self) -> usize;
    fn fault(&self) -> Option<AudioStreamFault>;
    fn callback_report(&self) -> AudioCallbackReport;
    /// Wakes `thread`, the worker, when capture samples land; a device without it wakes the
    /// worker only by its [`WORKER_TICK`] deadline.
    fn wake_on_capture(&self, _thread: thread::Thread) {}
    /// What the first fault was, as the backend told it; `None` where the device says nothing
    /// more than its fault code.
    fn failure_detail(&self) -> Option<AudioFailureDetail> {
        None
    }
}
impl AudioWorkerStreams for DesktopAudioStreams {
    fn start(&self) -> Result<(), AudioPlatformError> {
        self.start()
    }
    fn pause(&self) -> Result<(), AudioPlatformError> {
        self.pause()
    }
    fn selected_devices(&self) -> &SelectedAudioDevices {
        self.selected_devices()
    }
    fn drain_capture(&self, maximum: usize) -> Vec<f32> {
        self.drain_capture(maximum)
    }
    fn queue_playback(&self, samples: &[f32]) -> usize {
        self.queue_playback(samples)
    }
    fn playback_queued(&self) -> usize {
        self.playback_queued()
    }
    fn fault(&self) -> Option<AudioStreamFault> {
        self.fault()
    }
    fn callback_report(&self) -> AudioCallbackReport {
        self.callback_report()
    }
    fn wake_on_capture(&self, thread: thread::Thread) {
        self.wake_on_capture(thread);
    }
    fn failure_detail(&self) -> Option<AudioFailureDetail> {
        self.failure_detail()
    }
}

/// The worker wakes when the device delivers capture (its period: 10 ms on WASAPI, 20 ms on
/// Android), and at the latest this long after its last pass (code review P5 #7): playback must
/// be topped up and faults and the stop checked even while no capture arrives (an input that
/// stalled, a lost device), and 10 ms keeps the refill within a WASAPI period.
const WORKER_TICK: Duration = Duration::from_millis(10);
const CAPTURE_DRAIN_MILLIS: u32 = 40;
const PLAYBACK_PULL_FRAMES: usize = 4;

pub trait DesktopAudioBridge: Send + 'static {
    /// A platform lifecycle/permission fault invalidates these streams while the media lives on.
    fn platform_fault(&self) -> Option<AudioStreamFault> {
        None
    }
    fn is_muted(&self) -> bool;
    fn is_stopped(&self) -> bool;
    /// The worker ended on `error` (a device fault, among others), on its
    /// own thread; what that means for the bridge's side is the bridge's
    /// call: a voice media runs on and the devices are reopened.
    fn fail(&mut self, error: &DesktopAudioWorkerError);
    /// [`Self::fail`], with what the backend told of the fault when the device said more.
    fn fail_with_detail(
        &mut self,
        error: &DesktopAudioWorkerError,
        _detail: Option<AudioFailureDetail>,
    ) {
        self.fail(error);
    }
    fn submit_capture(&mut self, frame: DesktopAudioCaptureFrame) -> bool;
    fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame>;
}

pub struct DesktopAudioCaptureFrame {
    pcm: Vec<i16>,
    capture_timestamp_us: u64,
    discontinuous: bool,
}

impl DesktopAudioCaptureFrame {
    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }

    #[must_use]
    pub const fn capture_timestamp_us(&self) -> u64 {
        self.capture_timestamp_us
    }

    pub fn into_parts(self) -> (Vec<i16>, u64, bool) {
        (self.pcm, self.capture_timestamp_us, self.discontinuous)
    }
}

pub struct DesktopAudioPlayoutFrame {
    pcm: Vec<i16>,
}

impl DesktopAudioPlayoutFrame {
    pub fn new(pcm: Vec<i16>) -> Result<Self, DesktopAudioWorkerError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(DesktopAudioWorkerError::PlayoutSamples(pcm.len()));
        }
        Ok(Self { pcm })
    }

    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }
}

pub struct DesktopAudioWorker {
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<Result<(), DesktopAudioWorkerError>>>,
}

impl DesktopAudioWorker {
    pub fn spawn(
        streams: impl AudioWorkerStreams,
        bridge: impl DesktopAudioBridge,
    ) -> Result<Self, DesktopAudioWorkerError> {
        streams.start()?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let task = thread::Builder::new()
            .name("hub-audio-worker".to_owned())
            .spawn(move || {
                // The device worker feeds the output device every 5 ms: an MMCSS audio thread.
                let _priority = hub_audio::AudioThreadPriority::enter();
                let mut bridge = bridge;
                let result = run_worker(&streams, &mut bridge, worker_stop);
                if let Err(error) = &result {
                    bridge.fail_with_detail(error, streams.failure_detail());
                }
                result
            })
            .map_err(|_| DesktopAudioWorkerError::Spawn)?;
        Ok(Self {
            stop,
            task: Some(task),
        })
    }

    pub fn shutdown(mut self) -> Result<(), DesktopAudioWorkerError> {
        self.stop.store(true, Ordering::Release);
        self.wake();
        self.join()
    }

    fn wake(&self) {
        if let Some(task) = &self.task {
            task.thread().unpark();
        }
    }

    fn join(&mut self) -> Result<(), DesktopAudioWorkerError> {
        let Some(task) = self.task.take() else {
            return Ok(());
        };
        task.join().map_err(|_| DesktopAudioWorkerError::Panicked)?
    }
}

impl Drop for DesktopAudioWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }
}

fn run_worker(
    streams: &impl AudioWorkerStreams,
    bridge: &mut impl DesktopAudioBridge,
    stop: Arc<AtomicBool>,
) -> Result<(), DesktopAudioWorkerError> {
    let selected = streams.selected_devices();
    let input_rate_hz = selected.input_sample_rate_hz;
    let output_rate_hz = selected.output_sample_rate_hz;
    let mut pipeline = DesktopAudioPipeline::new(input_rate_hz, output_rate_hz)?;
    let max_capture_drain = usize::try_from(input_rate_hz / 1_000 * CAPTURE_DRAIN_MILLIS)
        .map_err(|_| DesktopAudioWorkerError::SampleRate)?;
    let started = Instant::now();
    let result = pump(
        streams,
        bridge,
        &stop,
        &mut pipeline,
        max_capture_drain,
        started,
    );
    // Logged however the worker ends: a failed device path is where the report matters most.
    log_pipeline_report(
        started.elapsed(),
        pipeline.report(),
        streams.callback_report(),
    );
    match result {
        Ok(()) => Ok(streams.pause()?),
        Err(error) => {
            let _ = streams.pause();
            Err(error)
        }
    }
}

/// Moves audio between the devices and the bridge until the worker stops or fails.
fn pump(
    streams: &impl AudioWorkerStreams,
    bridge: &mut impl DesktopAudioBridge,
    stop: &AtomicBool,
    pipeline: &mut DesktopAudioPipeline,
    max_capture_drain: usize,
    started: Instant,
) -> Result<(), DesktopAudioWorkerError> {
    let mut next_timestamp_us = None;
    let mut last_timestamp_us = 0_u64;
    // A worker opened mid-call (a device switch) restarts the capture clock while the voice
    // session's sequence runs on, so its first frame is a discontinuity for the receiver.
    let mut discontinuous = true;
    let mut previous_callback = streams.callback_report();
    streams.wake_on_capture(thread::current());

    while !stop.load(Ordering::Acquire) && !bridge.is_stopped() {
        if let Some(fault) = bridge.platform_fault() {
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        if let Some(fault) = streams.fault() {
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        let callback = streams.callback_report();
        if callback.capture_samples_dropped > previous_callback.capture_samples_dropped {
            discontinuous = true;
        }
        // A discontinuity restarts the capture clock, so a receiver's gap detection sees the
        // pause (code review P5 R#29); continuous frames step exactly 20 ms.
        if discontinuous {
            next_timestamp_us = None;
        }
        previous_callback = callback;

        if bridge.is_muted() {
            let _ = streams.drain_capture(usize::MAX);
            pipeline.clear_capture();
            discontinuous = true;
            next_timestamp_us = None;
        } else {
            let capture = streams.drain_capture(max_capture_drain);
            pipeline.push_capture(&capture)?;
            while let Some(pcm) = pipeline.next_capture_frame() {
                // Restarted from the clock, never behind the last frame's step.
                let timestamp = *next_timestamp_us.get_or_insert_with(|| {
                    u64::try_from(started.elapsed().as_micros())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1)
                        .max(last_timestamp_us.saturating_add(FRAME_TIMESTAMP_STEP_US))
                });
                last_timestamp_us = timestamp;
                discontinuous = !bridge.submit_capture(DesktopAudioCaptureFrame {
                    pcm,
                    capture_timestamp_us: timestamp,
                    discontinuous,
                });
                next_timestamp_us =
                    (!discontinuous).then(|| timestamp.saturating_add(FRAME_TIMESTAMP_STEP_US));
            }
        }

        for _ in 0..PLAYBACK_PULL_FRAMES {
            let Some(frame) = bridge.try_next_playout() else {
                break;
            };
            pipeline.queue_playout(frame.pcm())?;
        }
        let playback = pipeline.drain_playback_for_device(streams.playback_queued())?;
        let _ = streams.queue_playback(&playback);
        thread::park_timeout(WORKER_TICK);
    }
    Ok(())
}

/// Logs what the device path lost while the worker ran: samples the bounded queues dropped,
/// queued playback trimmed after a stall, and what the device callbacks dropped or missed.
/// Nonzero values tell a local stall from a network one when a call sounded broken.
fn log_pipeline_report(
    elapsed: Duration,
    pipeline: crate::AudioPipelineReport,
    callback: AudioCallbackReport,
) {
    tracing::info!(
        duration_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        capture_samples_dropped = pipeline.capture_samples_dropped,
        playback_samples_dropped = pipeline.playback_samples_dropped,
        playback_samples_trimmed = pipeline.playback_samples_trimmed,
        callback_capture_dropped = callback.capture_samples_dropped,
        callback_playback_dropped = callback.playback_samples_dropped,
        callback_playback_missing = callback.playback_samples_missing,
        "media: audio pipeline report"
    );
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopAudioWorkerError {
    #[error("desktop audio worker thread could not start")]
    Spawn,
    #[error("desktop audio worker thread panicked")]
    Panicked,
    #[error("desktop audio worker sample rate is unsupported")]
    SampleRate,
    #[error("desktop audio worker received {0} playout samples instead of 960")]
    PlayoutSamples(usize),
    #[error("desktop audio stream failed: {0:?}")]
    StreamFault(AudioStreamFault),
    #[error(transparent)]
    Platform(#[from] crate::AudioPlatformError),
    #[error(transparent)]
    Pipeline(#[from] AudioPipelineError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioSampleFormat, callback_ring::CallbackRing};
    use std::sync::Mutex;

    struct FakeStreams {
        capture: Arc<CallbackRing>,
        selected: SelectedAudioDevices,
    }

    impl AudioWorkerStreams for FakeStreams {
        fn start(&self) -> Result<(), AudioPlatformError> {
            Ok(())
        }
        fn pause(&self) -> Result<(), AudioPlatformError> {
            Ok(())
        }
        fn selected_devices(&self) -> &SelectedAudioDevices {
            &self.selected
        }
        fn drain_capture(&self, maximum: usize) -> Vec<f32> {
            self.capture.drain(maximum)
        }
        fn queue_playback(&self, _samples: &[f32]) -> usize {
            0
        }
        fn playback_queued(&self) -> usize {
            0
        }
        fn fault(&self) -> Option<AudioStreamFault> {
            None
        }
        fn callback_report(&self) -> AudioCallbackReport {
            AudioCallbackReport::default()
        }
        fn wake_on_capture(&self, thread: thread::Thread) {
            self.capture.wake_on_push(thread);
        }
    }

    #[derive(Clone, Default)]
    struct FakeBridge {
        muted: Arc<AtomicBool>,
        frames: Arc<Mutex<Vec<(u64, bool)>>>,
    }

    impl DesktopAudioBridge for FakeBridge {
        fn is_muted(&self) -> bool {
            self.muted.load(Ordering::Acquire)
        }
        fn is_stopped(&self) -> bool {
            false
        }
        fn fail(&mut self, _error: &DesktopAudioWorkerError) {}
        fn submit_capture(&mut self, frame: DesktopAudioCaptureFrame) -> bool {
            let mut frames = self.frames.lock().unwrap();
            frames.push((frame.capture_timestamp_us, frame.discontinuous));
            true
        }
        fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
            None
        }
    }

    fn wait_for_frames(bridge: &FakeBridge, count: usize) -> Vec<(u64, bool)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let frames = bridge.frames.lock().unwrap().clone();
            if frames.len() >= count || Instant::now() > deadline {
                return frames;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Code review P5 R#29: after a mute the capture clock restarts, so the first frame after
    /// it carries the pause in its timestamp, not the last frame's plus 20 ms.
    #[test]
    fn a_frame_after_a_mute_is_stamped_from_the_clock_and_marked_discontinuous() {
        let capture = Arc::new(CallbackRing::new(48_000));
        let streams = FakeStreams {
            capture: Arc::clone(&capture),
            selected: SelectedAudioDevices {
                input_device_id: Some("in".into()),
                output_device_id: "out".into(),
                input_sample_rate_hz: 48_000,
                output_sample_rate_hz: 48_000,
                input_channels: 1,
                output_channels: 1,
                input_sample_format: AudioSampleFormat::F32,
                output_sample_format: AudioSampleFormat::F32,
            },
        };
        let bridge = FakeBridge::default();
        let worker = DesktopAudioWorker::spawn(streams, bridge.clone()).unwrap();
        // The resampler holds a little back: four frames' worth gives at least two frames.
        capture.push_interleaved_mono(&[0.1_f32; FRAME_SAMPLES_PER_CHANNEL * 4], 1);
        let before = wait_for_frames(&bridge, 2);
        assert!(before.len() >= 2, "{before:?}");
        assert_eq!(before[1].0 - before[0].0, FRAME_TIMESTAMP_STEP_US);
        assert!(!before[1].1);
        let last = *before.last().unwrap();

        bridge.muted.store(true, Ordering::Release);
        thread::sleep(Duration::from_millis(200));
        let muted = bridge.frames.lock().unwrap().len();
        bridge.muted.store(false, Ordering::Release);
        thread::sleep(Duration::from_millis(30));
        capture.push_interleaved_mono(&[0.1_f32; FRAME_SAMPLES_PER_CHANNEL * 4], 1);
        let after = wait_for_frames(&bridge, muted + 1);
        worker.shutdown().unwrap();
        assert!(after.len() > muted, "{after:?}");
        let (resumed, discontinuous) = after[muted];
        assert!(
            discontinuous,
            "the first frame after the mute is a discontinuity"
        );
        assert!(
            resumed - last.0 >= 150_000,
            "stamped from the clock: {} us after the last frame",
            resumed - last.0
        );
    }
}
