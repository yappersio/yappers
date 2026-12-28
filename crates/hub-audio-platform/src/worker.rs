use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use hub_audio::{EchoReference, FRAME_SAMPLES_PER_CHANNEL, FRAME_TIMESTAMP_STEP_US};

use crate::{
    AudioCallbackReport, AudioFailureDetail, AudioPipelineError, AudioPlatformError,
    AudioStreamFault, DesktopAudioPipeline, DesktopAudioStreams, SelectedAudioDevices,
    echo_reference::ReferenceFeed, system_tap::SystemTap,
};

/// The worker's native-device seam; CPAL desktop and Android voice-communication share all DSP.
pub trait AudioWorkerStreams: Send + 'static {
    fn start(&self) -> Result<(), AudioPlatformError>;
    fn pause(&self) -> Result<(), AudioPlatformError>;
    fn selected_devices(&self) -> &SelectedAudioDevices;
    fn drain_capture(&self, maximum: usize) -> Vec<f32>;
    fn queue_playback(&self, samples: &[f32]) -> usize;
    fn playback_queued(&self) -> usize;
    /// What the output device played since the last look, silence included, mono at its rate,
    /// `maximum` samples at most, for the echo canceller; `None` where the device does not tell
    /// (a phone, whose system cancels the echo itself).
    fn drain_played(&self, _maximum: usize) -> Option<Vec<f32>> {
        None
    }
    /// The output is worn on the ears: no echo of other apps' sound to take off, and a tap of
    /// it would only muffle the voice while the canceller finds that out.
    fn output_is_worn(&self) -> bool {
        false
    }
    fn fault(&self) -> Option<AudioStreamFault>;
    fn callback_report(&self) -> AudioCallbackReport;
    /// A running, unmuted stream that delivers no capture buffer for this long faults; `None`
    /// where the platform does not watch for a silent capture callback, or while the stream waits
    /// for the system to let it run. Asked on every pass.
    fn capture_stall_timeout(&self) -> Option<Duration> {
        None
    }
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
    fn drain_played(&self, maximum: usize) -> Option<Vec<f32>> {
        Some(self.drain_played(maximum))
    }
    fn output_is_worn(&self) -> bool {
        self.output_is_worn()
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
/// How long a mute lasts before the tap of the system's output stops with it: push-to-talk
/// does not start it anew with every word.
const TAP_MUTE_GRACE: Duration = Duration::from_secs(5);

pub trait DesktopAudioBridge: Send + 'static {
    /// A platform lifecycle/permission fault invalidates these streams while the media lives on.
    fn platform_fault(&self) -> Option<AudioStreamFault> {
        None
    }
    fn is_muted(&self) -> bool;
    fn is_stopped(&self) -> bool;
    /// Whether the echo canceller may take the whole system's output as its reference now: only
    /// in a call, and only where the person was asked if the system asks for it.
    fn wants_system_reference(&self) -> bool {
        false
    }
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
    reference: Option<EchoReference>,
}

impl DesktopAudioCaptureFrame {
    /// What the speakers played meanwhile, for the echo canceller alone; `None` where the
    /// device does not tell.
    pub fn take_reference(&mut self) -> Option<EchoReference> {
        self.reference.take()
    }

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
    let mut counts = CaptureCounts::default();
    let result = pump(
        streams,
        bridge,
        &stop,
        &mut pipeline,
        max_capture_drain,
        started,
        &mut counts,
    );
    // Logged however the worker ends: a failed device path is where the report matters most.
    log_pipeline_report(
        started.elapsed(),
        pipeline.report(),
        streams.callback_report(),
        counts,
    );
    match result {
        Ok(()) => Ok(streams.pause()?),
        Err(error) => {
            let _ = streams.pause();
            Err(error)
        }
    }
}

/// Whether the tap of the system's whole output runs now: only for a call that asked for it, with
/// a microphone open that is not muted for long, and not where the output is worn on the ears.
fn tap_wanted(microphone: bool, worn: bool, muted_for: Option<Duration>, asked: bool) -> bool {
    asked && microphone && !worn && muted_for.is_none_or(|muted| muted < TAP_MUTE_GRACE)
}

/// A pass this long after the one before means the process itself did not run.
const HELD_PASS: Duration = Duration::from_millis(500);

/// Capture frames the worker passed on or skipped for silence.
#[derive(Clone, Copy, Default)]
struct CaptureCounts {
    captured_frames: u64,
    muted_frames_skipped: u64,
}

/// Moves audio between the devices and the bridge until the worker stops or fails.
fn pump(
    streams: &impl AudioWorkerStreams,
    bridge: &mut impl DesktopAudioBridge,
    stop: &AtomicBool,
    pipeline: &mut DesktopAudioPipeline,
    max_capture_drain: usize,
    started: Instant,
    counts: &mut CaptureCounts,
) -> Result<(), DesktopAudioWorkerError> {
    let mut next_timestamp_us = None;
    let mut last_timestamp_us = 0_u64;
    // A worker opened mid-call (a device switch) restarts the capture clock while the voice
    // session's sequence runs on, so its first frame is a discontinuity for the receiver.
    let mut discontinuous = true;
    let mut previous_callback = streams.callback_report();
    let selected = streams.selected_devices();
    let mut references = ReferenceFeed::new(selected.output_sample_rate_hz)?;
    let microphone = selected.input_device_id.is_some();
    // As much time as one pass takes of the capture, so a backlog of both is worked off in step.
    let max_played_drain = usize::try_from(selected.output_sample_rate_hz / 1_000)
        .map_err(|_| DesktopAudioWorkerError::SampleRate)?
        * CAPTURE_DRAIN_MILLIS as usize;
    let mut tap: Option<SystemTap> = None;
    let mut muted_since: Option<Instant> = None;
    let mut last_capture_at = Instant::now();
    let mut last_pass_at = last_capture_at;
    streams.wake_on_capture(thread::current());

    while !stop.load(Ordering::Acquire) && !bridge.is_stopped() {
        if let Some(fault) = bridge.platform_fault() {
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        if let Some(fault) = streams.fault() {
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        let callback = streams.callback_report();
        if callback.capture_buffers != previous_callback.capture_buffers {
            // The clock is read here, in the worker loop, never in the device callback.
            last_capture_at = Instant::now();
        }
        if callback.capture_samples_dropped > previous_callback.capture_samples_dropped {
            discontinuous = true;
        }
        // A discontinuity restarts the capture clock, so a receiver's gap detection sees the
        // pause (code review P5 R#29); continuous frames step exactly 20 ms.
        if discontinuous {
            next_timestamp_us = None;
        }
        previous_callback = callback;

        let muted = bridge.is_muted();
        // A process the system held still for a while saw no buffer, and none was lost.
        let held = last_pass_at.elapsed() >= HELD_PASS;
        last_pass_at = Instant::now();
        match streams.capture_stall_timeout() {
            Some(timeout) if !muted && !held => {
                if last_capture_at.elapsed() >= timeout {
                    return Err(DesktopAudioWorkerError::StreamFault(
                        AudioStreamFault::DeviceUnavailable,
                    ));
                }
            }
            _ => last_capture_at = last_pass_at,
        }
        let played = streams.drain_played(if muted { usize::MAX } else { max_played_drain });
        let told = played.is_some();
        if let Some(played) = played.filter(|_| microphone) {
            references.played(&played)?;
        }
        if muted {
            muted_since.get_or_insert_with(Instant::now);
        } else {
            muted_since = None;
        }
        let wanted = told
            && tap_wanted(
                microphone,
                streams.output_is_worn(),
                muted_since.map(|since| since.elapsed()),
                bridge.wants_system_reference(),
            );
        if wanted && tap.is_none() {
            tap = SystemTap::new();
        }
        if let Some(tap) = &tap {
            tap.set_wanted(wanted);
            references.tapped(&tap.drain());
        }
        if muted {
            // The time runs on as silence, frame by frame with what was played meanwhile, so
            // the unmute finds the echo canceller aligned as the mute left it. Nothing the
            // microphone heard is kept.
            let heard = streams.drain_capture(usize::MAX).len();
            pipeline.push_capture(&vec![0.0; heard])?;
            loop {
                let ready = pipeline.capture_frames_ready();
                if ready == 0 {
                    break;
                }
                let _ = pipeline.next_capture_frame();
                let _ = references.take(ready);
                counts.captured_frames = counts.captured_frames.saturating_add(1);
                counts.muted_frames_skipped = counts.muted_frames_skipped.saturating_add(1);
            }
            discontinuous = true;
            next_timestamp_us = None;
        } else {
            let capture = streams.drain_capture(max_capture_drain);
            pipeline.push_capture(&capture)?;
            loop {
                let ready = pipeline.capture_frames_ready();
                let Some(pcm) = pipeline.next_capture_frame() else {
                    break;
                };
                counts.captured_frames = counts.captured_frames.saturating_add(1);
                let reference = told.then(|| references.take(ready));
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
                    reference,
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
    counts: CaptureCounts,
) {
    tracing::info!(
        duration_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        capture_samples_dropped = pipeline.capture_samples_dropped,
        playback_samples_dropped = pipeline.playback_samples_dropped,
        playback_samples_trimmed = pipeline.playback_samples_trimmed,
        callback_capture_dropped = callback.capture_samples_dropped,
        callback_playback_dropped = callback.playback_samples_dropped,
        callback_playback_missing = callback.playback_samples_missing,
        captured_frames = counts.captured_frames,
        frames_skipped_as_muted = counts.muted_frames_skipped,
        interruptions = callback.interruptions,
        route_changes = callback.route_changes,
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
    #[error(transparent)]
    Reference(#[from] crate::ResamplerError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioSampleFormat, callback_ring::CallbackRing};
    use std::sync::{Mutex, atomic::AtomicU64};

    struct FakeStreams {
        capture: Arc<CallbackRing>,
        /// `None` as on a phone, whose device does not tell what it played.
        played: Option<Arc<CallbackRing>>,
        selected: SelectedAudioDevices,
        stall_timeout: Option<Duration>,
        capture_buffers: Arc<AtomicU64>,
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
        fn drain_played(&self, maximum: usize) -> Option<Vec<f32>> {
            Some(self.played.as_ref()?.drain(maximum))
        }
        fn fault(&self) -> Option<AudioStreamFault> {
            None
        }
        fn callback_report(&self) -> AudioCallbackReport {
            AudioCallbackReport {
                capture_buffers: self.capture_buffers.load(Ordering::Relaxed),
                ..AudioCallbackReport::default()
            }
        }
        fn capture_stall_timeout(&self) -> Option<Duration> {
            self.stall_timeout
        }
        fn wake_on_capture(&self, thread: thread::Thread) {
            self.capture.wake_on_push(thread);
        }
    }

    #[derive(Clone, Default)]
    struct FakeBridge {
        muted: Arc<AtomicBool>,
        frames: Arc<Mutex<Vec<(u64, bool)>>>,
        /// Each frame's sound and what the speakers played with it.
        heard: Arc<Mutex<Vec<Heard>>>,
        failures: Arc<Mutex<Vec<String>>>,
    }

    type Heard = (Vec<i16>, Option<EchoReference>);

    impl DesktopAudioBridge for FakeBridge {
        fn is_muted(&self) -> bool {
            self.muted.load(Ordering::Acquire)
        }
        fn is_stopped(&self) -> bool {
            false
        }
        fn fail(&mut self, error: &DesktopAudioWorkerError) {
            self.failures.lock().unwrap().push(error.to_string());
        }
        fn submit_capture(&mut self, mut frame: DesktopAudioCaptureFrame) -> bool {
            let reference = frame.take_reference();
            self.heard
                .lock()
                .unwrap()
                .push((frame.pcm.clone(), reference));
            let mut frames = self.frames.lock().unwrap();
            frames.push((frame.capture_timestamp_us, frame.discontinuous));
            true
        }
        fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
            None
        }
    }

    fn streams(capture: &Arc<CallbackRing>, played: Option<&Arc<CallbackRing>>) -> FakeStreams {
        FakeStreams {
            capture: Arc::clone(capture),
            played: played.map(Arc::clone),
            stall_timeout: None,
            capture_buffers: Arc::new(AtomicU64::new(0)),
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
        }
    }

    /// Plays and records 10 ms blocks side by side as two devices do: block `n` plays the level
    /// `n / 1000`, and the microphone hears the same, or `mic`.
    fn run_devices(
        capture: &CallbackRing,
        played: &CallbackRing,
        blocks: std::ops::Range<usize>,
        mic: Option<f32>,
    ) {
        for block in blocks {
            let level = block as f32 / 1_000.0;
            played.push(&[level; 480]);
            capture.push_interleaved_mono(&[mic.unwrap_or(level); 480], 1);
            thread::sleep(Duration::from_millis(2));
        }
        thread::sleep(Duration::from_millis(60));
    }

    /// The block a sample was played or heard in (see [`run_devices`]).
    fn block_of(sample: i16) -> f32 {
        f32::from(sample) / f32::from(i16::MAX) * 1_000.0
    }

    /// Each capture frame brings what the output played since the last one; a mute moves
    /// neither against the other, and nothing the microphone heard while muted ever comes.
    #[test]
    fn capture_and_reference_stay_a_pair_through_a_mute() {
        let capture = Arc::new(CallbackRing::new(48_000));
        let played = Arc::new(CallbackRing::new(48_000));
        let bridge = FakeBridge::default();
        let worker =
            DesktopAudioWorker::spawn(streams(&capture, Some(&played)), bridge.clone()).unwrap();
        // Muted for 60 blocks, then for two, too few to look like capture that was lost.
        let mut spoken = Vec::new();
        for (open, muted) in [(1..41, 41..101), (101..181, 181..183), (183..263, 263..263)] {
            let from = bridge.heard.lock().unwrap().len();
            run_devices(&capture, &played, open, None);
            let to = bridge.heard.lock().unwrap().len();
            spoken.push(from..to);
            bridge.muted.store(true, Ordering::Release);
            thread::sleep(Duration::from_millis(40));
            run_devices(&capture, &played, muted, Some(0.9));
            assert_eq!(
                bridge.heard.lock().unwrap().len(),
                to,
                "nothing leaves a muted microphone"
            );
            bridge.muted.store(false, Ordering::Release);
            thread::sleep(Duration::from_millis(40));
        }
        worker.shutdown().unwrap();

        let heard = bridge.heard.lock().unwrap();
        let loudest = heard.iter().flat_map(|(pcm, _)| pcm).max().unwrap();
        assert!(
            block_of(*loudest) < 300.0,
            "what was said while muted stays unheard: {loudest}"
        );
        for frames in spoken {
            assert!(frames.len() > 10, "{frames:?}");
            let heard = &heard[frames];
            // As much was played as was recorded: a surplus would stay in the echo canceller as
            // delay for the rest of the call.
            let blocks: usize = heard
                .iter()
                .map(|(_, reference)| reference.as_ref().unwrap().pcm().len() / 480)
                .sum();
            assert!(
                blocks.abs_diff(2 * heard.len()) <= 1,
                "{blocks} blocks for {} frames",
                heard.len()
            );
            // And it is the sound of the same moment, give or take the resampler and a callback.
            let (pcm, reference) = &heard[heard.len() / 2];
            let last = reference.as_ref().unwrap().pcm().last().unwrap();
            let ahead = block_of(*last) - block_of(*pcm.last().unwrap());
            assert!((-0.1..=2.1).contains(&ahead), "{ahead} blocks ahead");
        }
    }

    #[test]
    fn a_device_that_does_not_tell_what_it_played_brings_no_reference() {
        let capture = Arc::new(CallbackRing::new(48_000));
        let bridge = FakeBridge::default();
        let worker = DesktopAudioWorker::spawn(streams(&capture, None), bridge.clone()).unwrap();
        capture.push_interleaved_mono(&[0.1_f32; FRAME_SAMPLES_PER_CHANNEL * 4], 1);
        wait_for_frames(&bridge, 2);
        worker.shutdown().unwrap();
        let heard = bridge.heard.lock().unwrap();
        assert!(!heard.is_empty() && heard.iter().all(|(_, reference)| reference.is_none()));
    }

    #[test]
    fn a_running_unmuted_stream_without_a_capture_buffer_faults_once() {
        let capture = Arc::new(CallbackRing::new(48_000));
        let mut fake = streams(&capture, None);
        fake.stall_timeout = Some(Duration::from_millis(80));
        let bridge = FakeBridge::default();
        let worker = DesktopAudioWorker::spawn(fake, bridge.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while bridge.failures.lock().unwrap().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(bridge.failures.lock().unwrap().len(), 1);
        assert!(matches!(
            worker.shutdown(),
            Err(DesktopAudioWorkerError::StreamFault(
                AudioStreamFault::DeviceUnavailable
            ))
        ));
        thread::sleep(Duration::from_millis(80));
        assert_eq!(
            bridge.failures.lock().unwrap().len(),
            1,
            "a stalled capture reports one fault"
        );
    }

    #[test]
    fn a_muted_or_still_capturing_stream_is_not_faulted_for_silence() {
        let capture = Arc::new(CallbackRing::new(48_000));
        let mut muted_streams = streams(&capture, None);
        muted_streams.stall_timeout = Some(Duration::from_millis(60));
        let muted_bridge = FakeBridge::default();
        muted_bridge.muted.store(true, Ordering::Release);
        let muted_worker = DesktopAudioWorker::spawn(muted_streams, muted_bridge.clone()).unwrap();
        thread::sleep(Duration::from_millis(180));
        assert!(muted_bridge.failures.lock().unwrap().is_empty());
        muted_worker.shutdown().unwrap();

        let mut delivering = streams(&capture, None);
        let buffers = Arc::clone(&delivering.capture_buffers);
        delivering.stall_timeout = Some(Duration::from_millis(80));
        let bridge = FakeBridge::default();
        let worker = DesktopAudioWorker::spawn(delivering, bridge.clone()).unwrap();
        for _ in 0..7 {
            thread::sleep(Duration::from_millis(30));
            buffers.fetch_add(1, Ordering::Relaxed);
        }
        assert!(bridge.failures.lock().unwrap().is_empty());
        worker.shutdown().unwrap();
    }

    /// The system's sound is heard only for a call that asked, by an open microphone.
    #[test]
    fn the_tap_runs_only_for_a_call_with_an_open_microphone() {
        assert!(tap_wanted(true, false, None, true));
        assert!(!tap_wanted(true, false, None, false), "nobody asked");
        assert!(!tap_wanted(false, false, None, true), "no microphone");
        assert!(!tap_wanted(true, true, None, true), "headphones");
        assert!(tap_wanted(true, false, Some(Duration::from_secs(1)), true));
        assert!(
            !tap_wanted(true, false, Some(TAP_MUTE_GRACE), true),
            "muted"
        );
        assert!(
            !FakeBridge::default().wants_system_reference(),
            "a bridge asks by itself"
        );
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
        let streams = streams(&capture, None);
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
