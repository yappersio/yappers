use std::sync::Arc;

use hub_app::{AudioCaptureFrame, LiveAudioMediaHandle, MediaQueuePush, MeterReading, VoiceTuning};
use hub_audio_platform::{
    AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo, AudioDeviceSelection,
    AudioFailureDetail, AudioOpenError, AudioPlatformError, AudioStreamFault, DesktopAudioBridge,
    DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame, DesktopAudioStreams, DesktopAudioWorker,
    DesktopAudioWorkerError, MicTestBridge, MicTestControls,
};

use crate::voice_audio::SoundPreviewStreams;
use crate::voice_audio::{
    MicTestStreams, SystemEcho, VoiceAudioBackend, VoiceAudioDevice, VoiceAudioDevices,
    VoiceAudioError, VoiceAudioFailure, VoiceAudioStreams, VoiceDeviceSelection, VoiceStreamFault,
    VoiceTransmitGate,
};
#[cfg(any(target_os = "android", test))]
struct AndroidIdle {
    started: std::time::Instant,
    policy: crate::voice_idle::VoiceIdlePolicy,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))] // Android idle-mute delivery state.
    session: u64,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    // Android native voice activity meter.
    last_voice_counter: u64,
}

// Retained by the actual session, not its replaceable hardware worker. Weak media owners
// bound retention; explicit native session end removes exactly its own entry.
#[cfg(any(target_os = "android", test))]
struct RetainedAndroidIdle {
    media: std::sync::Weak<LiveAudioMediaHandle>,
    state: Arc<std::sync::Mutex<AndroidIdle>>,
}
#[cfg(any(target_os = "android", test))]
static ANDROID_IDLE_SESSIONS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::BTreeMap<u64, RetainedAndroidIdle>>,
> = std::sync::OnceLock::new();
#[cfg(any(target_os = "android", test))]
fn android_idle(
    media: &Arc<LiveAudioMediaHandle>,
    gate: &VoiceTransmitGate,
    session: u64,
) -> Result<Arc<std::sync::Mutex<AndroidIdle>>, VoiceAudioError> {
    if session == 0 {
        return Err(VoiceAudioError::DeviceUnavailable);
    }
    let mut sessions = ANDROID_IDLE_SESSIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    sessions.retain(|_, value| {
        value
            .media
            .upgrade()
            .is_some_and(|owner| !owner.is_stopped())
    });
    if let Some(previous) = sessions.get(&session) {
        if previous
            .media
            .upgrade()
            .is_some_and(|owner| Arc::ptr_eq(&owner, media))
        {
            return Ok(Arc::clone(&previous.state));
        }
        return Err(VoiceAudioError::DeviceUnavailable);
    }
    if sessions.len() >= 2 {
        return Err(VoiceAudioError::DeviceBusy);
    }
    let state = Arc::new(std::sync::Mutex::new(AndroidIdle {
        started: std::time::Instant::now(),
        policy: crate::voice_idle::VoiceIdlePolicy::new(gate.idle_reset()),
        session,
        last_voice_counter: media.voice_activity_counter(),
    }));
    sessions.insert(
        session,
        RetainedAndroidIdle {
            media: Arc::downgrade(media),
            state: Arc::clone(&state),
        },
    );
    Ok(state)
}
#[cfg(any(target_os = "android", test))]
pub(crate) fn end_android_idle(session: u64) {
    if let Some(sessions) = ANDROID_IDLE_SESSIONS.get() {
        sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session);
    }
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn android_speech_activity(session: u64) -> Option<u64> {
    use hub_core::limits::MAX_JS_SAFE_INTEGER;
    let sessions = ANDROID_IDLE_SESSIONS.get()?.lock().ok()?;
    let media = sessions.get(&session)?.media.upgrade()?;
    if media.is_stopped() {
        return None;
    }
    Some(media.voice_activity_counter().min(MAX_JS_SAFE_INTEGER))
}

/// Moves audio between the worker and a media handle, a voice channel's or a
/// DM call's. Capture counts as muted while the handle is muted or `gate`
/// holds it back (push-to-talk, plan slice V8), so the worker drains it
/// unsent either way. A worker that fails reports why on `fault` and leaves
/// the media running: a lost device never ends the call or its share.
struct HubDesktopAudioBridge {
    #[cfg(target_os = "android")]
    idle: Arc<std::sync::Mutex<AndroidIdle>>,
    media: Arc<LiveAudioMediaHandle>,
    gate: Arc<VoiceTransmitGate>,
    fault: Option<VoiceStreamFault>,
}
#[cfg(target_os = "android")]
impl Drop for HubDesktopAudioBridge {
    fn drop(&mut self) {
        if self.media.is_stopped() {
            let key = self
                .idle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .session;
            crate::android_audio::ended(key);
        }
    }
}

/// Windows captures its own sound without asking. macOS from 14.2 asks the person, so it waits for
/// the switch in the voice settings. A phone cancels its echo itself.
fn system_echo() -> SystemEcho {
    if cfg!(target_os = "windows") {
        SystemEcho::Always
    } else if cfg!(target_os = "macos") && hub_audio_platform::SystemAudioCapture::probe() {
        SystemEcho::Asked
    } else {
        SystemEcho::Never
    }
}

impl DesktopAudioBridge for HubDesktopAudioBridge {
    fn platform_fault(&self) -> Option<AudioStreamFault> {
        #[cfg(target_os = "android")]
        {
            let mut idle = self
                .idle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let elapsed = idle.started.elapsed();
            let reset = self.gate.idle_reset();
            let counter = self.media.voice_activity_counter();
            let speech = counter != idle.last_voice_counter;
            idle.last_voice_counter = counter;
            if idle
                .policy
                .observe(elapsed, speech, self.media.is_muted(), reset)
            {
                crate::android_audio::request_idle_mute(idle.session, reset);
            }
        }
        None
    }
    fn is_muted(&self) -> bool {
        self.media.is_muted() || !self.gate.transmits()
    }

    fn is_stopped(&self) -> bool {
        self.media.is_stopped()
    }

    fn wants_system_reference(&self) -> bool {
        match system_echo() {
            SystemEcho::Never => false,
            SystemEcho::Always => true,
            SystemEcho::Asked => self.media.settings().system_echo(),
        }
    }

    fn fail(&mut self, error: &DesktopAudioWorkerError) {
        self.fail_with_detail(error, None);
    }

    fn fail_with_detail(
        &mut self,
        error: &DesktopAudioWorkerError,
        detail: Option<AudioFailureDetail>,
    ) {
        if let Some(fault) = self.fault.take() {
            let _ = fault.send(worker_voice_failure(error, detail));
        }
    }

    fn submit_capture(&mut self, mut frame: DesktopAudioCaptureFrame) -> bool {
        let reference = frame.take_reference();
        let (pcm, _, discontinuous) = frame.into_parts();
        let timestamp = self.media.next_capture_timestamp_us(discontinuous);
        let Ok(frame) = AudioCaptureFrame::new(pcm, timestamp) else {
            return false;
        };
        let frame = frame.with_echo_reference(reference);
        let frame = if discontinuous {
            frame.with_discontinuity()
        } else {
            frame
        };
        self.media.submit_capture(frame) == MediaQueuePush::Queued
    }

    fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
        let frame = self.media.try_next_playout()?;
        DesktopAudioPlayoutFrame::new(frame.pcm().to_vec()).ok()
    }
}

/// Voice audio on Windows, macOS and Linux (plan slice V8), for voice
/// channels and DM calls alike: the devices `hub-audio-platform` lists,
/// opened as streams one audio worker moves between the devices and the
/// voice media.
pub(crate) struct PlatformVoiceAudio;

impl PlatformVoiceAudio {
    /// Opens the devices for `purpose` under `session` (mobile takes its audio session with
    /// them; desktop needs neither).
    fn open_for(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
        purpose: crate::voice_audio::VoiceAudioPurpose,
        session: u64,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _ = (purpose, session);
        #[cfg(target_os = "android")]
        if media.is_stopped() {
            return Err(VoiceAudioError::DeviceUnavailable.into());
        }
        #[cfg(target_os = "ios")]
        if media.is_stopped() {
            return Err(VoiceAudioError::DeviceUnavailable.into());
        }
        #[cfg(target_os = "android")]
        let lease = crate::android_audio::acquire(media.is_muted(), purpose, session)?;
        #[cfg(target_os = "android")]
        if media.is_stopped() {
            return Err(VoiceAudioError::DeviceUnavailable.into());
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(|error| open_voice_failure(&error))?;
        // Where a worker that fails to start leaves its streams' detail.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let failure = streams.failure_slot();
        #[cfg(target_os = "android")]
        let streams =
            crate::android_audio::AndroidNativeStreams::open(selection, lease.session_key())?;
        #[cfg(target_os = "ios")]
        let streams = crate::ios_audio::IosNativeStreams::open_for(
            selection,
            Arc::downgrade(&media),
            purpose,
            session,
        )?;
        // The system default may find no microphone on a desktop; a phone's session always has one.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let microphone = streams.selected_devices().input_device_id.is_some();
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let microphone = true;
        let bridge = HubDesktopAudioBridge {
            #[cfg(target_os = "android")]
            idle: android_idle(&media, &gate, session)?,
            media,
            gate,
            fault: Some(fault),
        };
        #[cfg(target_os = "android")]
        let bridge = crate::android_audio::GuardedAudioBridge::new(bridge, lease);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_failure(&error, failure.get()))?;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_failure(&error, None))?;
        Ok(Box::new(PlatformVoiceStreams { worker, microphone }))
    }
}

impl VoiceAudioBackend for PlatformVoiceAudio {
    fn system_echo(&self) -> SystemEcho {
        system_echo()
    }

    fn open_with_purpose(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
        purpose: crate::voice_audio::VoiceAudioPurpose,
        session: u64,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        self.open_for(selection, media, gate, fault, purpose, session)
    }
    fn watch_devices(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send>> {
        hub_audio_platform::AudioDeviceWatch::start(on_change)
            .map(|watch| Box::new(watch) as Box<dyn Send>)
    }

    fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
        #[cfg(target_os = "android")]
        crate::android_audio::ensure_initialized()?;
        let catalog = AudioDeviceCatalog::system_default().map_err(|error| match error {
            AudioDeviceCatalogError::UnsupportedPlatform => VoiceAudioError::Unsupported,
            AudioDeviceCatalogError::Enumeration => VoiceAudioError::Failed,
        })?;
        let device = |info: &AudioDeviceInfo, is_default: bool| VoiceAudioDevice {
            id: info.id.clone(),
            name: info.name.clone(),
            is_default,
        };
        Ok(VoiceAudioDevices {
            inputs: catalog
                .devices
                .iter()
                .filter(|info| info.supports_input)
                .map(|info| device(info, info.default_input))
                .collect(),
            outputs: catalog
                .devices
                .iter()
                .filter(|info| info.supports_output)
                .map(|info| device(info, info.default_output))
                .collect(),
        })
    }

    fn open(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        self.open_for(
            selection,
            media,
            gate,
            fault,
            crate::voice_audio::VoiceAudioPurpose::Space,
            0,
        )
    }

    fn open_mic_test(
        &self,
        selection: &VoiceDeviceSelection,
        tuning: VoiceTuning,
        hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
        #[cfg(target_os = "android")]
        let lease = crate::android_audio::acquire_test()?;
        let controls = Arc::new(MicTestControls::new(tuning, hearing));
        let bridge =
            MicTestBridge::new(Arc::clone(&controls)).map_err(|_| VoiceAudioError::Failed)?;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(|error| {
            tracing::warn!(%error, "voice audio: the microphone test's devices do not open");
            open_voice_failure(&error).error
        })?;
        #[cfg(target_os = "android")]
        let streams =
            crate::android_audio::AndroidNativeStreams::open(selection, lease.session_key())?;
        #[cfg(target_os = "ios")]
        let streams = crate::ios_audio::IosNativeStreams::open_test(selection)?;
        #[cfg(target_os = "android")]
        let bridge = crate::android_audio::GuardedAudioBridge::new(bridge, lease);
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_error(&error))?;
        Ok(Box::new(PlatformMicTest { controls, worker }))
    }

    /// The same output-only `cpal` stream on every platform: a phone's
    /// system output (AAudio on Android, Core Audio on iOS) plays it as a
    /// desktop's does, and no microphone is opened, so no record permission
    /// is asked for.
    fn open_sound_preview(
        &self,
        selection: &VoiceDeviceSelection,
        frames: Vec<Vec<i16>>,
    ) -> Result<Box<dyn SoundPreviewStreams>, VoiceAudioError> {
        // AAudio finds its devices through the app context the plugin set.
        #[cfg(target_os = "android")]
        crate::android_audio::ensure_initialized()?;
        // The call's voice-processing unit owns the audio session while it runs.
        #[cfg(target_os = "ios")]
        if crate::ios_audio::voice_session_open() {
            return Err(VoiceAudioError::DeviceBusy);
        }
        let streams = DesktopAudioStreams::open_playback(&sound_preview_output(selection))
            .map_err(|error| open_voice_failure(&error).error)?;
        let bridge = SoundPreviewBridge {
            frames: frames.into(),
            tail: SOUND_PREVIEW_TAIL_FRAMES,
            finished: Arc::default(),
        };
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_error(&error))?;
        Ok(Box::new(PlatformSoundPreview { worker }))
    }
}

/// The output a sound preview opens for `selection`: its output device,
/// never a microphone. The iPhone's voice-processing route is no device of
/// its own outside a call, so it plays on the system output.
fn sound_preview_output(selection: &VoiceDeviceSelection) -> AudioDeviceSelection {
    AudioDeviceSelection {
        input_device_id: None,
        output_device_id: selection
            .output_device_id
            .clone()
            .filter(|id| id != hub_audio_platform::IOS_VOICE_PROCESSING_DEVICE_ID),
    }
}

/// Silent frames a preview plays after its clip, so the device plays the
/// clip's last frames out before the output closes.
const SOUND_PREVIEW_TAIL_FRAMES: usize = 10;

/// Feeds a preview's frames to the output once, then a short silence, and
/// takes no capture: the streams open no microphone.
struct SoundPreviewBridge {
    frames: std::collections::VecDeque<Vec<i16>>,
    tail: usize,
    finished: Arc<std::sync::atomic::AtomicBool>,
}

impl DesktopAudioBridge for SoundPreviewBridge {
    fn is_muted(&self) -> bool {
        true
    }

    fn is_stopped(&self) -> bool {
        self.finished.load(std::sync::atomic::Ordering::Acquire)
    }

    fn fail(&mut self, _error: &DesktopAudioWorkerError) {
        self.finished
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn submit_capture(&mut self, _frame: DesktopAudioCaptureFrame) -> bool {
        false
    }

    fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
        let pcm = match self.frames.pop_front() {
            Some(frame) => frame,
            None if self.tail > 0 => {
                self.tail -= 1;
                vec![0; hub_audio::FRAME_SAMPLES_PER_CHANNEL]
            }
            None => {
                self.finished
                    .store(true, std::sync::atomic::Ordering::Release);
                return None;
            }
        };
        DesktopAudioPlayoutFrame::new(pcm).ok()
    }
}

/// A preview's open output, on every platform.
struct PlatformSoundPreview {
    worker: DesktopAudioWorker,
}

impl SoundPreviewStreams for PlatformSoundPreview {
    fn shutdown(self: Box<Self>) {
        let _ = self.worker.shutdown();
    }
}

/// A voice channel's open devices on Windows, macOS and Linux: their audio
/// worker, and whether it captures a microphone.
struct PlatformVoiceStreams {
    worker: DesktopAudioWorker,
    microphone: bool,
}

impl VoiceAudioStreams for PlatformVoiceStreams {
    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError> {
        self.worker
            .shutdown()
            .map_err(|error| worker_voice_error(&error))
    }

    fn has_microphone(&self) -> bool {
        self.microphone
    }
}

/// The microphone test's open devices on Windows, macOS and Linux: their
/// audio worker and the controls it shares with the test's bridge.
struct PlatformMicTest {
    controls: Arc<MicTestControls>,
    worker: DesktopAudioWorker,
}

impl MicTestStreams for PlatformMicTest {
    fn set_tuning(&self, tuning: VoiceTuning) {
        self.controls.set_tuning(tuning);
    }

    fn set_hearing(&self, hearing: bool) {
        self.controls.set_hearing(hearing);
    }

    fn read_level(&self) -> MeterReading {
        self.controls.read_level()
    }

    fn is_stopped(&self) -> bool {
        self.controls.is_stopped()
    }

    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError> {
        self.worker
            .shutdown()
            .map_err(|error| worker_voice_error(&error))
    }
}

/// Devices that did not open, classified by what the backend said, the detail kept for the log.
fn open_voice_failure(error: &AudioOpenError) -> VoiceAudioFailure {
    VoiceAudioFailure::detailed(error.detail.clone())
}

/// A worker that ended or never started on `error`, classified by the backend's `detail` when
/// the device gave one.
fn worker_voice_failure(
    error: &DesktopAudioWorkerError,
    detail: Option<AudioFailureDetail>,
) -> VoiceAudioFailure {
    match detail {
        Some(detail) => VoiceAudioFailure::detailed(detail),
        None => VoiceAudioFailure::plain(worker_voice_error(error)),
    }
}

fn platform_voice_error(error: AudioPlatformError) -> VoiceAudioError {
    match error {
        AudioPlatformError::DeviceId | AudioPlatformError::DeviceUnavailable => {
            VoiceAudioError::DeviceUnavailable
        }
        AudioPlatformError::UnsupportedFormat => VoiceAudioError::UnsupportedFormat,
        AudioPlatformError::Configuration => VoiceAudioError::Failed,
        AudioPlatformError::BuildInput(fault)
        | AudioPlatformError::BuildOutput(fault)
        | AudioPlatformError::StartInput(fault)
        | AudioPlatformError::StartOutput(fault)
        | AudioPlatformError::PauseInput(fault)
        | AudioPlatformError::PauseOutput(fault) => fault_voice_error(fault),
    }
}

fn worker_voice_error(error: &DesktopAudioWorkerError) -> VoiceAudioError {
    match error {
        DesktopAudioWorkerError::StreamFault(fault) => fault_voice_error(*fault),
        DesktopAudioWorkerError::Platform(error) => platform_voice_error(*error),
        DesktopAudioWorkerError::Spawn
        | DesktopAudioWorkerError::Panicked
        | DesktopAudioWorkerError::SampleRate
        | DesktopAudioWorkerError::PlayoutSamples(_)
        | DesktopAudioWorkerError::Pipeline(_)
        | DesktopAudioWorkerError::Reference(_) => VoiceAudioError::Failed,
    }
}

const fn fault_voice_error(fault: AudioStreamFault) -> VoiceAudioError {
    match fault {
        AudioStreamFault::DeviceBusy => VoiceAudioError::DeviceBusy,
        AudioStreamFault::DeviceChanged
        | AudioStreamFault::DeviceUnavailable
        | AudioStreamFault::StreamInvalidated => VoiceAudioError::DeviceUnavailable,
        AudioStreamFault::PermissionDenied => VoiceAudioError::PermissionDenied,
        AudioStreamFault::RealtimeDenied
        | AudioStreamFault::Xrun
        | AudioStreamFault::ResourceExhausted
        | AudioStreamFault::Backend => VoiceAudioError::Failed,
    }
}

#[cfg(test)]
mod tests {
    /// Round 2: a preview's output plays its frames once, then a short
    /// silence, takes no capture and then reports itself finished.
    #[test]
    fn a_sound_preview_plays_its_frames_once_then_finishes() {
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut bridge = SoundPreviewBridge {
            frames: vec![vec![7; hub_audio::FRAME_SAMPLES_PER_CHANNEL]; 2].into(),
            tail: SOUND_PREVIEW_TAIL_FRAMES,
            finished: Arc::clone(&finished),
        };
        assert!(bridge.is_muted(), "a preview never captures");
        for _ in 0..2 {
            assert_eq!(bridge.try_next_playout().unwrap().pcm()[0], 7);
        }
        for _ in 0..SOUND_PREVIEW_TAIL_FRAMES {
            assert_eq!(bridge.try_next_playout().unwrap().pcm()[0], 0);
            assert!(!bridge.is_stopped());
        }
        assert!(bridge.try_next_playout().is_none());
        assert!(bridge.is_stopped());
        assert!(finished.load(std::sync::atomic::Ordering::Acquire));
    }

    use super::*;

    /// A preview opens the selected output alone, on a phone as on a desktop:
    /// never a microphone, and the iPhone's voice-processing route, no output
    /// of its own outside a call, falls to the system output.
    #[test]
    fn a_sound_preview_opens_the_selected_output_and_no_microphone() {
        let selection = |output: Option<&str>| VoiceDeviceSelection {
            input_device_id: Some("microphone".to_owned()),
            output_device_id: output.map(str::to_owned),
        };
        assert_eq!(
            sound_preview_output(&selection(Some("aaudio:7"))),
            AudioDeviceSelection {
                input_device_id: None,
                output_device_id: Some("aaudio:7".to_owned()),
            }
        );
        assert_eq!(
            sound_preview_output(&selection(Some(
                hub_audio_platform::IOS_VOICE_PROCESSING_DEVICE_ID
            ))),
            AudioDeviceSelection::default()
        );
        assert_eq!(
            sound_preview_output(&selection(None)),
            AudioDeviceSelection::default()
        );
    }

    #[test]
    fn a_lost_or_changed_device_is_reported_unavailable() {
        for fault in [
            AudioStreamFault::DeviceChanged,
            AudioStreamFault::DeviceUnavailable,
            AudioStreamFault::StreamInvalidated,
        ] {
            assert_eq!(
                worker_voice_error(&DesktopAudioWorkerError::StreamFault(fault)),
                VoiceAudioError::DeviceUnavailable
            );
        }
        assert_eq!(
            platform_voice_error(AudioPlatformError::DeviceId),
            VoiceAudioError::DeviceUnavailable
        );
        assert_eq!(
            platform_voice_error(AudioPlatformError::StartInput(
                AudioStreamFault::PermissionDenied
            )),
            VoiceAudioError::PermissionDenied
        );
        assert_eq!(
            worker_voice_error(&DesktopAudioWorkerError::StreamFault(
                AudioStreamFault::DeviceBusy
            )),
            VoiceAudioError::DeviceBusy
        );
        assert_eq!(
            worker_voice_error(&DesktopAudioWorkerError::Panicked),
            VoiceAudioError::Failed
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Owner bug 2026-10-03: a lost sound card ended the call and its share,
    /// since a failed worker stopped the media. It reports the fault once,
    /// and the media runs on.
    #[test]
    fn a_failed_worker_reports_its_fault_once_and_leaves_the_media_running() {
        let (handle, _io) = hub_app::live_audio_media_channel();
        let media = Arc::new(handle);
        let (fault, mut reported) = tokio::sync::oneshot::channel();
        let mut bridge = HubDesktopAudioBridge {
            media: Arc::clone(&media),
            gate: Arc::new(VoiceTransmitGate::default()),
            fault: Some(fault),
        };
        bridge.fail(&DesktopAudioWorkerError::StreamFault(
            AudioStreamFault::DeviceUnavailable,
        ));
        bridge.fail(&DesktopAudioWorkerError::Panicked);
        assert!(!media.is_stopped());
        assert_eq!(
            reported.try_recv(),
            Ok(VoiceAudioFailure::plain(VoiceAudioError::DeviceUnavailable))
        );
    }

    /// The 0.0.1 report: a call's devices failed as a bare `Failed`. A fault the backend told
    /// more of reaches the keeper with its detail, classified by the backend's own kind.
    #[test]
    fn a_fault_with_the_backends_detail_keeps_it_and_is_classified_by_it() {
        let (handle, _io) = hub_app::live_audio_media_channel();
        let (fault, mut reported) = tokio::sync::oneshot::channel();
        let mut bridge = HubDesktopAudioBridge {
            media: Arc::new(handle),
            gate: Arc::new(VoiceTransmitGate::default()),
            fault: Some(fault),
        };
        let detail = AudioFailureDetail {
            cause: hub_audio_platform::AudioFailureCause::Busy,
            direction: Some(hub_audio_platform::AudioDirection::Input),
            device: Some("Microphone (USB)".to_owned()),
            chosen: false,
            backend: Some("DeviceBusy: AUDCLNT_E_DEVICE_IN_USE".to_owned()),
        };
        bridge.fail_with_detail(
            &DesktopAudioWorkerError::StreamFault(AudioStreamFault::Backend),
            Some(detail.clone()),
        );
        let failure = reported.try_recv().unwrap();
        assert_eq!(failure.error, VoiceAudioError::DeviceBusy);
        assert_eq!(failure.detail, Some(detail));
        let logged = failure.to_string();
        assert!(logged.starts_with("device_busy"), "{logged}");
        assert!(logged.contains("Microphone (USB)"), "{logged}");
        assert!(logged.contains("AUDCLNT_E_DEVICE_IN_USE"), "{logged}");
    }

    #[test]
    fn an_unsupported_format_is_its_own_error() {
        assert_eq!(
            platform_voice_error(AudioPlatformError::UnsupportedFormat),
            VoiceAudioError::UnsupportedFormat
        );
        assert_eq!(
            platform_voice_error(AudioPlatformError::Configuration),
            VoiceAudioError::Failed
        );
        assert_eq!(
            VoiceAudioError::UnsupportedFormat.code(),
            "unsupported_format"
        );
    }
}

#[cfg(test)]
mod android_idle_tests {
    use super::*;
    #[test]
    fn native_idle_deadline_survives_worker_reopen_and_old_session_cleanup() {
        let (handle, _io) = hub_app::live_audio_media_channel();
        let media = Arc::new(handle);
        let gate = VoiceTransmitGate::default();
        let key = crate::voice_audio::next_audio_session();
        assert_eq!(android_speech_activity(key), None);
        let first = android_idle(&media, &gate, key).unwrap();
        assert_eq!(android_speech_activity(key), Some(0));
        assert_eq!(
            android_speech_activity(key),
            Some(0),
            "readback does not consume activity"
        );
        {
            let mut idle = first.lock().unwrap();
            idle.started = std::time::Instant::now() - std::time::Duration::from_secs(540);
            assert!(
                !idle
                    .policy
                    .observe(std::time::Duration::from_secs(540), false, false, 0)
            );
        }
        drop(first);
        let reopened = android_idle(&media, &gate, key).unwrap();
        {
            let mut idle = reopened.lock().unwrap();
            assert!(idle.started.elapsed() >= std::time::Duration::from_secs(540));
            assert!(
                idle.policy
                    .observe(std::time::Duration::from_secs(600), false, false, 0)
            );
        }
        let next = crate::voice_audio::next_audio_session();
        let new_call = android_idle(&media, &gate, next).unwrap();
        end_android_idle(key);
        assert_eq!(android_speech_activity(key), None);
        assert_eq!(android_speech_activity(next), Some(0));
        assert!(
            Arc::ptr_eq(&new_call, &android_idle(&media, &gate, next).unwrap()),
            "old end cannot reset the later session"
        );
        assert!(!new_call.lock().unwrap().policy.observe(
            std::time::Duration::from_secs(1),
            false,
            false,
            0
        ));
        media.stop();
        assert_eq!(android_speech_activity(next), None);
        end_android_idle(next);
    }
}
