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
    AudioCallbackReport, AudioPipelineError, AudioPlatformError, AudioStreamFault,
    DesktopAudioPipeline, DesktopAudioStreams, SelectedAudioDevices,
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
}

const WORKER_TICK: Duration = Duration::from_millis(5);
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

    #[must_use]
    pub const fn is_discontinuous(&self) -> bool {
        self.discontinuous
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
                let mut bridge = bridge;
                let result = run_worker(streams, &mut bridge, worker_stop);
                if let Err(error) = &result {
                    bridge.fail(error);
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
        self.join()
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
    }
}

fn run_worker(
    streams: impl AudioWorkerStreams,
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
    let mut next_timestamp_us = None;
    // A worker opened mid-call (a device switch) restarts the capture clock while the voice
    // session's sequence runs on, so its first frame is a discontinuity for the receiver.
    let mut discontinuous = true;
    let mut previous_callback = streams.callback_report();

    while !stop.load(Ordering::Acquire) && !bridge.is_stopped() {
        if let Some(fault) = bridge.platform_fault() {
            let _ = streams.pause();
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        if let Some(fault) = streams.fault() {
            let _ = streams.pause();
            return Err(DesktopAudioWorkerError::StreamFault(fault));
        }
        let callback = streams.callback_report();
        if callback.capture_samples_dropped > previous_callback.capture_samples_dropped {
            discontinuous = true;
        }
        previous_callback = callback;

        if bridge.is_muted() {
            let _ = streams.drain_capture(usize::MAX);
            pipeline.clear_capture();
            discontinuous = true;
        } else {
            let capture = streams.drain_capture(max_capture_drain);
            pipeline.push_capture(&capture)?;
            while let Some(pcm) = pipeline.next_capture_frame() {
                let timestamp = *next_timestamp_us.get_or_insert_with(|| {
                    u64::try_from(started.elapsed().as_micros())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1)
                });
                discontinuous = !bridge.submit_capture(DesktopAudioCaptureFrame {
                    pcm,
                    capture_timestamp_us: timestamp,
                    discontinuous,
                });
                next_timestamp_us = Some(timestamp.saturating_add(FRAME_TIMESTAMP_STEP_US));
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
        thread::sleep(WORKER_TICK);
    }
    streams.pause()?;
    Ok(())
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
