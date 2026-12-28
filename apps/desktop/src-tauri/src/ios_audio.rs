//! iOS voice-processing I/O. The Objective-C half owns AVAudioSession and AudioUnit;
//! callbacks exchange bounded PCM with the existing Rust media worker.
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_app::LiveAudioMediaHandle;
use hub_audio_platform::{
    AudioCallbackReport, AudioPlatformError, AudioSampleFormat, AudioStreamFault,
    AudioWorkerStreams, IOS_VOICE_PROCESSING_DEVICE_ID, NativeAudioBuffers, SelectedAudioDevices,
};

use crate::{
    mobile_audio_commands::MobileAudioState,
    voice_audio::{VoiceAudioError, VoiceAudioPurpose, VoiceDeviceSelection},
};

/// A running, unmuted VoiceProcessingIO stream that gives no buffer for this long faults.
pub(crate) const CAPTURE_STALL_TIMEOUT: Duration = Duration::from_secs(2);

type PcmCapture = unsafe extern "C" fn(*const c_void, *const i16, u32);
type PcmPlayback = unsafe extern "C" fn(*const c_void, *mut i16, u32);
type Fault = unsafe extern "C" fn(*const c_void);
unsafe extern "C" {
    fn yappers_voice_open(
        speaker: bool,
        direct_call: bool,
        context: *const c_void,
        capture: PcmCapture,
        playback: PcmPlayback,
        fault: Fault,
        result: *mut *mut c_void,
    ) -> i32;
    fn yappers_voice_start(handle: *mut c_void) -> i32;
    fn yappers_voice_pause(handle: *mut c_void) -> i32;
    fn yappers_voice_close(handle: *mut c_void);
    fn yappers_voice_set_speaker(handle: *mut c_void, speaker: bool) -> i32;
    fn yappers_voice_route(handle: *mut c_void) -> i32;
    fn yappers_voice_running(handle: *mut c_void) -> bool;
    fn yappers_voice_stats(handle: *mut c_void, interruptions: *mut u64, route_changes: *mut u64);
}

unsafe extern "C" fn capture(context: *const c_void, data: *const i16, len: u32) {
    if context.is_null() || data.is_null() || len > 4096 {
        return;
    }
    // SAFETY: the stream retains this Arc until native callbacks have stopped.
    let io = unsafe { &*(context.cast::<NativeAudioBuffers>()) };
    io.capture_pcm16(unsafe { std::slice::from_raw_parts(data, len as usize) });
}
unsafe extern "C" fn playback(context: *const c_void, data: *mut i16, len: u32) {
    if data.is_null() {
        return;
    }
    let samples = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    if context.is_null() || len > 4096 {
        samples.fill(0);
        return;
    }
    let io = unsafe { &*(context.cast::<NativeAudioBuffers>()) };
    io.playback_pcm16(samples);
}
unsafe extern "C" fn interrupted(context: *const c_void) {
    if !context.is_null() {
        let io = unsafe { &*(context.cast::<NativeAudioBuffers>()) };
        io.report_fault(hub_audio_platform::AudioStreamFault::DeviceUnavailable);
    }
}

struct Active {
    key: u64,
    handle: usize,
    started: bool,
    media: Option<Weak<LiveAudioMediaHandle>>,
}
static ACTIVE: OnceLock<Mutex<Option<Active>>> = OnceLock::new();
static OPENING: AtomicBool = AtomicBool::new(false);
fn active() -> &'static Mutex<Option<Active>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

/// Whether a call or the microphone test holds the voice-processing unit,
/// which owns the audio session while it runs.
pub(crate) fn voice_session_open() -> bool {
    OPENING.load(Ordering::Acquire)
        || active()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
}

pub(crate) fn route_state(
    speaker: Option<bool>,
    expected: Option<u64>,
) -> Result<MobileAudioState, String> {
    let mut lock = active().lock().map_err(|_| "audio_failed".to_owned())?;
    let Some(current) = lock.as_mut() else {
        if speaker.is_some() {
            return Err("audio_failed".to_owned());
        }
        return Ok(MobileAudioState {
            supported: true,
            ..Default::default()
        });
    };
    if let Some(requested) = speaker {
        if expected != Some(current.key)
            || unsafe { yappers_voice_set_speaker(current.handle as *mut c_void, requested) } != 0
        {
            return Err("audio_failed".to_owned());
        }
    }
    let route = match unsafe { yappers_voice_route(current.handle as *mut c_void) } {
        1 => Some("earpiece".to_owned()),
        2 => Some("speaker".to_owned()),
        3 => Some("wired".to_owned()),
        4 => Some("bluetooth".to_owned()),
        _ => None,
    };
    Ok(MobileAudioState {
        supported: true,
        active: current.started,
        session_key: Some(current.key),
        speaker: route.as_deref() == Some("speaker"),
        route,
        aec_available: Some(true),
        aec_enabled: Some(current.started),
        capture_active: current.started,
        muted: crate::mobile_audio_commands::ios_live_muted(current.media.as_ref()),
        ..Default::default()
    })
}

pub(crate) struct IosNativeStreams {
    key: u64,
    handle: NonNull<c_void>,
    io: Arc<NativeAudioBuffers>,
    selected: SelectedAudioDevices,
}
// The worker alone starts/pauses/drops this native handle; callbacks only touch the Arc rings.
unsafe impl Send for IosNativeStreams {}
impl IosNativeStreams {
    pub(crate) fn open(
        selection: &VoiceDeviceSelection,
        purpose: VoiceAudioPurpose,
        key: u64,
        media: Option<Weak<LiveAudioMediaHandle>>,
    ) -> Result<Self, VoiceAudioError> {
        if key == 0
            || selection
                .input_device_id
                .as_deref()
                .is_some_and(|id| id != IOS_VOICE_PROCESSING_DEVICE_ID)
            || selection
                .output_device_id
                .as_deref()
                .is_some_and(|id| id != IOS_VOICE_PROCESSING_DEVICE_ID)
        {
            return Err(VoiceAudioError::DeviceUnavailable);
        }
        if OPENING.swap(true, Ordering::AcqRel) {
            return Err(VoiceAudioError::DeviceBusy);
        }
        struct Opening;
        impl Drop for Opening {
            fn drop(&mut self) {
                OPENING.store(false, Ordering::Release);
            }
        }
        let _opening = Opening;
        {
            let lock = active().lock().map_err(|_| VoiceAudioError::Failed)?;
            if lock.is_some() {
                return Err(VoiceAudioError::DeviceBusy);
            }
        }
        let io = Arc::new(NativeAudioBuffers::new());
        let context = Arc::as_ptr(&io).cast::<c_void>();
        let mut handle = std::ptr::null_mut();
        let speaker = matches!(
            purpose,
            VoiceAudioPurpose::Space | VoiceAudioPurpose::MicrophoneTest
        );
        let result = unsafe {
            yappers_voice_open(
                speaker,
                matches!(purpose, VoiceAudioPurpose::Direct),
                context,
                capture,
                playback,
                interrupted,
                &mut handle,
            )
        };
        if result != 0 {
            return Err(if result == 2 {
                VoiceAudioError::PermissionDenied
            } else {
                VoiceAudioError::DeviceUnavailable
            });
        }
        let handle = NonNull::new(handle).ok_or(VoiceAudioError::DeviceUnavailable)?;
        let mut lock = match active().lock() {
            Ok(lock) => lock,
            Err(_) => {
                unsafe { yappers_voice_close(handle.as_ptr()) };
                return Err(VoiceAudioError::Failed);
            }
        };
        if lock.is_some() {
            unsafe { yappers_voice_close(handle.as_ptr()) };
            return Err(VoiceAudioError::DeviceBusy);
        }
        *lock = Some(Active {
            key,
            handle: handle.as_ptr() as usize,
            started: false,
            media,
        });
        Ok(Self {
            key,
            handle,
            io,
            selected: SelectedAudioDevices {
                input_device_id: Some(IOS_VOICE_PROCESSING_DEVICE_ID.to_owned()),
                output_device_id: IOS_VOICE_PROCESSING_DEVICE_ID.to_owned(),
                input_sample_rate_hz: 48_000,
                output_sample_rate_hz: 48_000,
                input_channels: 1,
                output_channels: 1,
                input_sample_format: AudioSampleFormat::I16,
                output_sample_format: AudioSampleFormat::I16,
            },
        })
    }
    pub(crate) fn open_for(
        selection: &VoiceDeviceSelection,
        media: Weak<LiveAudioMediaHandle>,
        purpose: VoiceAudioPurpose,
        key: u64,
    ) -> Result<Self, VoiceAudioError> {
        Self::open(selection, purpose, key, Some(media))
    }
    pub(crate) fn open_test(selection: &VoiceDeviceSelection) -> Result<Self, VoiceAudioError> {
        Self::open(
            selection,
            VoiceAudioPurpose::MicrophoneTest,
            crate::voice_audio::next_audio_session(),
            None,
        )
    }
}
impl AudioWorkerStreams for IosNativeStreams {
    fn start(&self) -> Result<(), AudioPlatformError> {
        if unsafe { yappers_voice_start(self.handle.as_ptr()) } != 0 {
            return Err(AudioPlatformError::StartInput(
                AudioStreamFault::DeviceUnavailable,
            ));
        }
        if let Ok(mut lock) = active().lock() {
            if let Some(current) = lock.as_mut() {
                if current.key == self.key {
                    current.started = true;
                }
            }
        }
        Ok(())
    }
    fn pause(&self) -> Result<(), AudioPlatformError> {
        if unsafe { yappers_voice_pause(self.handle.as_ptr()) } != 0 {
            return Err(AudioPlatformError::PauseInput(
                AudioStreamFault::DeviceUnavailable,
            ));
        }
        if let Ok(mut lock) = active().lock() {
            if let Some(current) = lock.as_mut() {
                if current.key == self.key {
                    current.started = false;
                }
            }
        }
        Ok(())
    }
    fn selected_devices(&self) -> &SelectedAudioDevices {
        &self.selected
    }
    fn drain_capture(&self, maximum: usize) -> Vec<f32> {
        self.io.drain_capture(maximum)
    }
    fn queue_playback(&self, samples: &[f32]) -> usize {
        self.io.queue_playback(samples)
    }
    fn playback_queued(&self) -> usize {
        self.io.playback_queued()
    }
    fn fault(&self) -> Option<AudioStreamFault> {
        self.io.fault()
    }
    fn callback_report(&self) -> AudioCallbackReport {
        let mut report = self.io.report();
        // SAFETY: the native handle lives while this stream is open; the counters are atomics.
        unsafe {
            yappers_voice_stats(
                self.handle.as_ptr(),
                &mut report.interruptions,
                &mut report.route_changes,
            );
        }
        report
    }
    fn capture_stall_timeout(&self) -> Option<Duration> {
        // SAFETY: the native handle lives while this stream is open; the flag is atomic.
        // An interrupted stream, or one CallKit has not started yet, is no stalled one.
        unsafe { yappers_voice_running(self.handle.as_ptr()) }.then_some(CAPTURE_STALL_TIMEOUT)
    }
}
impl Drop for IosNativeStreams {
    fn drop(&mut self) {
        // The command handler reads the native handle while holding this lock.
        // Close under the same lock so a route query cannot race disposal.
        let mut lock = active()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unsafe {
            yappers_voice_close(self.handle.as_ptr());
        }
        if lock.as_ref().is_some_and(|current| current.key == self.key) {
            *lock = None;
        }
    }
}
