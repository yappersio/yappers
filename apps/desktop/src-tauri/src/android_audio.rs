//! Android SDK communication devices behind the existing Rust DSP worker.
//! JNI moves bounded PCM directly between native device threads and Rust rings; never UI RPC.
//! This private module intentionally keeps the process-wide JNI context, stream registry,
//! permission epoch and session leases together: callbacks and owner commands must share
//! exactly one lifetime and invalidation boundary, independent of Activity recreation.

use crate::voice_audio::VoiceAudioError;
use hub_audio_platform::{
    AudioStreamFault, DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame,
    DesktopAudioWorkerError,
};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tauri::tao::platform::android::prelude::{
    GlobalRef, JNIEnv, JObject,
    jni::sys::{JNI_FALSE, JNI_TRUE, jboolean},
};
use tauri::{
    Manager, Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

static CONTEXT: OnceLock<GlobalRef> = OnceLock::new();
static CONTEXT_LOCK: Mutex<()> = Mutex::new(());
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static PERMITTED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(1);
static CONTROL: OnceLock<Arc<dyn NativeControl>> = OnceLock::new();
static ACTION: OnceLock<Arc<dyn Fn(u64, u8, u64) + Send + Sync>> = OnceLock::new();
pub(crate) fn request_idle_mute(key: u64, reset: u64) {
    if let Some(action) = ACTION.get() {
        action(key, 1, reset);
    }
}
pub(crate) fn notify_muted(key: u64, muted: bool, idle: bool) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if let Some(control) = CONTROL.get() {
        let control = control.clone();
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        tauri::async_runtime::spawn_blocking(move || control.muted(key, muted, idle, sequence));
    }
}
pub(crate) fn ended(key: u64) {
    crate::audio::end_android_idle(key);
    if let Some(control) = CONTROL.get() {
        // Callers may hold a media mutex on a runtime worker; the native end is key-scoped.
        let control = control.clone();
        tauri::async_runtime::spawn_blocking(move || control.ended(key));
    }
}
thread_local! { static PURPOSE: std::cell::Cell<(crate::voice_audio::VoiceAudioPurpose,u64)> = const { std::cell::Cell::new((crate::voice_audio::VoiceAudioPurpose::Space,0)) }; }
pub(crate) fn current_session() -> u64 {
    PURPOSE.with(|value| value.get().1)
}
pub(crate) fn with_purpose<T>(
    purpose: crate::voice_audio::VoiceAudioPurpose,
    session: u64,
    operation: impl FnOnce() -> T,
) -> T {
    let before = PURPOSE.with(|value| value.replace((purpose, session)));
    struct Reset((crate::voice_audio::VoiceAudioPurpose, u64));
    impl Drop for Reset {
        fn drop(&mut self) {
            PURPOSE.with(|value| value.set(self.0));
        }
    }
    let _reset = Reset(before);
    operation()
}
pub(crate) fn acquire_test() -> Result<AudioLease, VoiceAudioError> {
    with_purpose(
        crate::voice_audio::VoiceAudioPurpose::MicrophoneTest,
        crate::voice_audio::next_audio_session(),
        || acquire(false),
    )
}
pub(crate) fn route_state(
    speaker: Option<bool>,
    expected: Option<u64>,
) -> Result<crate::mobile_audio_commands::MobileAudioState, String> {
    let mut state = CONTROL
        .get()
        .ok_or_else(|| "audio_failed".to_owned())?
        .route(speaker, expected)?;
    state.speech_activity = if state.active {
        state
            .session_key
            .and_then(crate::audio::android_speech_activity)
    } else {
        None
    };
    Ok(state)
}

static STREAMS: OnceLock<
    Mutex<std::collections::BTreeMap<u64, std::sync::Weak<hub_audio_platform::NativeAudioBuffers>>>,
> = OnceLock::new();
fn buffers(id: u64) -> Option<Arc<hub_audio_platform::NativeAudioBuffers>> {
    STREAMS.get()?.lock().ok()?.get(&id)?.upgrade()
}
pub(crate) struct AndroidNativeStreams {
    id: u64,
    session: u64,
    io: Arc<hub_audio_platform::NativeAudioBuffers>,
    control: Arc<dyn NativeControl>,
    selected: hub_audio_platform::SelectedAudioDevices,
}
impl AndroidNativeStreams {
    pub(crate) fn open(
        selection: &crate::voice_audio::VoiceDeviceSelection,
        session: u64,
    ) -> Result<Self, VoiceAudioError> {
        let control = CONTROL
            .get()
            .ok_or(VoiceAudioError::DeviceUnavailable)?
            .clone();
        let id = crate::voice_audio::next_audio_session();
        let io = Arc::new(hub_audio_platform::NativeAudioBuffers::new());
        {
            let mut map = STREAMS
                .get_or_init(|| Mutex::new(std::collections::BTreeMap::new()))
                .lock()
                .map_err(|_| VoiceAudioError::Failed)?;
            map.retain(|_, value| value.strong_count() > 0);
            if map.len() >= 2 {
                return Err(VoiceAudioError::DeviceBusy);
            }
            map.insert(id, Arc::downgrade(&io));
        }
        let stream = Self {
            id,
            session,
            io,
            control,
            selected: hub_audio_platform::SelectedAudioDevices {
                input_device_id: selection
                    .input_device_id
                    .clone()
                    .unwrap_or_else(|| "android-communication-input".to_owned()),
                output_device_id: selection
                    .output_device_id
                    .clone()
                    .unwrap_or_else(|| "android-communication-output".to_owned()),
                input_sample_rate_hz: 48_000,
                output_sample_rate_hz: 48_000,
                input_channels: 1,
                output_channels: 1,
                input_sample_format: hub_audio_platform::AudioSampleFormat::I16,
                output_sample_format: hub_audio_platform::AudioSampleFormat::I16,
            },
        };
        stream.control.streams(
            "createStreams",
            StreamRequest {
                id,
                session_key: session,
                input_device_id: selection
                    .input_device_id
                    .as_deref()
                    .map(hub_audio_platform::AudioDeviceCatalog::android_device_number)
                    .transpose()
                    .map_err(|_| VoiceAudioError::DeviceUnavailable)?,
                output_device_id: selection
                    .output_device_id
                    .as_deref()
                    .map(hub_audio_platform::AudioDeviceCatalog::android_device_number)
                    .transpose()
                    .map_err(|_| VoiceAudioError::DeviceUnavailable)?,
            },
        )?;
        Ok(stream)
    }
    fn command(&self, command: &str) -> Result<(), hub_audio_platform::AudioPlatformError> {
        self.control
            .streams(
                command,
                StreamRequest {
                    id: self.id,
                    session_key: self.session,
                    input_device_id: None,
                    output_device_id: None,
                },
            )
            .map_err(|error| {
                hub_audio_platform::AudioPlatformError::StartInput(
                    if error == VoiceAudioError::PermissionDenied {
                        AudioStreamFault::PermissionDenied
                    } else {
                        AudioStreamFault::DeviceUnavailable
                    },
                )
            })
    }
}
impl hub_audio_platform::AudioWorkerStreams for AndroidNativeStreams {
    fn start(&self) -> Result<(), hub_audio_platform::AudioPlatformError> {
        self.command("startStreams")
    }
    fn pause(&self) -> Result<(), hub_audio_platform::AudioPlatformError> {
        self.command("stopStreams")
    }
    fn selected_devices(&self) -> &hub_audio_platform::SelectedAudioDevices {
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
    fn callback_report(&self) -> hub_audio_platform::AudioCallbackReport {
        self.io.report()
    }
}
impl Drop for AndroidNativeStreams {
    fn drop(&mut self) {
        let _ = self.command("stopStreams");
        if let Some(map) = STREAMS.get() {
            if let Ok(mut map) = map.lock() {
                map.remove(&self.id);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidVoiceEngine_nativeCapture(
    env: JNIEnv<'_>,
    _: JObject<'_>,
    id: tauri::tao::platform::android::prelude::jni::sys::jlong,
    array: tauri::tao::platform::android::prelude::jni::objects::JShortArray<'_>,
    count: tauri::tao::platform::android::prelude::jni::sys::jint,
) {
    if !(1..=960).contains(&count) || !AVAILABLE.load(Ordering::Acquire) {
        return;
    }
    let Some(io) = buffers(id as u64) else { return };
    let mut data = [0i16; 960];
    if env
        .get_short_array_region(&array, 0, &mut data[..count as usize])
        .is_ok()
    {
        io.capture_pcm16(&data[..count as usize]);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidVoiceEngine_nativePlayback(
    env: JNIEnv<'_>,
    _: JObject<'_>,
    id: tauri::tao::platform::android::prelude::jni::sys::jlong,
    array: tauri::tao::platform::android::prelude::jni::objects::JShortArray<'_>,
) {
    let mut data = [0i16; 960];
    if AVAILABLE.load(Ordering::Acquire) {
        if let Some(io) = buffers(id as u64) {
            io.playback_pcm16(&mut data);
        }
    }
    let _ = env.set_short_array_region(&array, 0, &data);
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidVoiceEngine_nativeFault(
    _: JNIEnv<'_>,
    _: JObject<'_>,
    id: tauri::tao::platform::android::prelude::jni::sys::jlong,
    code: tauri::tao::platform::android::prelude::jni::sys::jint,
) {
    if let Some(io) = buffers(id as u64) {
        io.report_fault(code as u8);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidAudioPlugin_nativeAction(
    _: JNIEnv<'_>,
    _: JObject<'_>,
    key: tauri::tao::platform::android::prelude::jni::sys::jlong,
    action: tauri::tao::platform::android::prelude::jni::sys::jint,
) {
    if key <= 0 || !(0..=2).contains(&action) {
        return;
    }
    if let Some(callback) = ACTION.get() {
        callback(key as u64, action as u8, 0);
    }
}

trait NativeControl: Send + Sync {
    fn ended(&self, key: u64);
    fn muted(&self, key: u64, muted: bool, idle: bool, sequence: u64);
    fn acquire(
        &self,
        purpose: crate::voice_audio::VoiceAudioPurpose,
        session: u64,
        muted: bool,
    ) -> Result<(), VoiceAudioError>;
    fn streams(&self, command: &str, args: StreamRequest) -> Result<(), VoiceAudioError>;
    fn route(
        &self,
        speaker: Option<bool>,
        expected: Option<u64>,
    ) -> Result<crate::mobile_audio_commands::MobileAudioState, String>;
    fn release(&self, key: u64);
}

struct Control<R: Runtime>(PluginHandle<R>);
#[derive(Serialize)]
struct EmptyRequest {}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcquireRequest {
    kind: crate::voice_audio::VoiceAudioPurpose,
    session_key: u64,
    muted: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamRequest {
    id: u64,
    session_key: u64,
    input_device_id: Option<i32>,
    output_device_id: Option<i32>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RouteRequest {
    speaker: Option<bool>,
    expected_session_key: Option<u64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MutedRequest {
    session_key: u64,
    muted: bool,
    idle: bool,
    sequence: u64,
}
#[derive(Deserialize)]
struct StatusResponse {
    status: NativeStatus,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum NativeStatus {
    Granted,
    PermissionDenied,
    DeviceUnavailable,
    DeviceBusy,
    AudioFailed,
}
#[derive(Deserialize)]
struct EmptyResponse {}

impl<R: Runtime> NativeControl for Control<R> {
    fn ended(&self, key: u64) {
        let _: Result<EmptyResponse, _> = self.0.run_mobile_plugin(
            "sessionEnded",
            MutedRequest {
                session_key: key,
                muted: false,
                idle: false,
                sequence: 0,
            },
        );
    }
    fn muted(&self, key: u64, muted: bool, idle: bool, sequence: u64) {
        let _: Result<EmptyResponse, _> = self.0.run_mobile_plugin(
            "callMuted",
            MutedRequest {
                session_key: key,
                muted,
                idle,
                sequence,
            },
        );
    }
    fn acquire(
        &self,
        purpose: crate::voice_audio::VoiceAudioPurpose,
        session: u64,
        muted: bool,
    ) -> Result<(), VoiceAudioError> {
        let response: StatusResponse = self
            .0
            .run_mobile_plugin(
                "acquire",
                AcquireRequest {
                    kind: purpose,
                    session_key: session,
                    muted,
                },
            )
            .map_err(|_| VoiceAudioError::Failed)?;
        match response.status {
            NativeStatus::Granted => Ok(()),
            NativeStatus::PermissionDenied => Err(VoiceAudioError::PermissionDenied),
            NativeStatus::DeviceUnavailable => Err(VoiceAudioError::DeviceUnavailable),
            NativeStatus::DeviceBusy => Err(VoiceAudioError::DeviceBusy),
            NativeStatus::AudioFailed => Err(VoiceAudioError::Failed),
        }
    }
    fn streams(&self, command: &str, args: StreamRequest) -> Result<(), VoiceAudioError> {
        let response: StatusResponse = self
            .0
            .run_mobile_plugin(command, args)
            .map_err(|_| VoiceAudioError::Failed)?;
        match response.status {
            NativeStatus::Granted => Ok(()),
            NativeStatus::PermissionDenied => Err(VoiceAudioError::PermissionDenied),
            NativeStatus::DeviceBusy => Err(VoiceAudioError::DeviceBusy),
            NativeStatus::DeviceUnavailable => Err(VoiceAudioError::DeviceUnavailable),
            _ => Err(VoiceAudioError::Failed),
        }
    }
    fn route(
        &self,
        speaker: Option<bool>,
        expected: Option<u64>,
    ) -> Result<crate::mobile_audio_commands::MobileAudioState, String> {
        self.0
            .run_mobile_plugin(
                "route",
                RouteRequest {
                    speaker,
                    expected_session_key: expected,
                },
            )
            .map_err(|_| "audio_failed".to_owned())
    }
    fn release(&self, key: u64) {
        let result: Result<EmptyResponse, _> = self.0.run_mobile_plugin(
            "release",
            MutedRequest {
                session_key: key,
                muted: false,
                idle: false,
                sequence: 0,
            },
        );
        if result.is_err() {
            tracing::warn!("Android audio focus release unavailable");
        }
    }
}

pub(crate) fn ensure_initialized() -> Result<(), VoiceAudioError> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(VoiceAudioError::DeviceUnavailable)
    }
}

pub(crate) struct AudioLease {
    control: Arc<dyn NativeControl>,
    epoch: u64,
    session: u64,
}
impl Drop for AudioLease {
    fn drop(&mut self) {
        self.control.release(self.session);
    }
}

fn lease_fault(
    permitted: bool,
    available: bool,
    epoch: u64,
    current: u64,
) -> Option<AudioStreamFault> {
    if !permitted {
        Some(AudioStreamFault::PermissionDenied)
    } else if !available || epoch != current {
        Some(AudioStreamFault::DeviceUnavailable)
    } else {
        None
    }
}

impl AudioLease {
    pub(crate) fn session_key(&self) -> u64 {
        self.session
    }
    fn fault(&self) -> Option<AudioStreamFault> {
        lease_fault(
            PERMITTED.load(Ordering::Acquire),
            AVAILABLE.load(Ordering::Acquire),
            self.epoch,
            EPOCH.load(Ordering::Acquire),
        )
    }
}

pub(crate) fn acquire(muted: bool) -> Result<AudioLease, VoiceAudioError> {
    ensure_initialized()?;
    let control = CONTROL
        .get()
        .ok_or(VoiceAudioError::DeviceUnavailable)?
        .clone();
    let (purpose, session) = PURPOSE.with(|value| value.get());
    control.acquire(purpose, session, muted)?;
    let lease = AudioLease {
        control,
        session,
        epoch: EPOCH.load(Ordering::Acquire),
    };
    match lease.fault() {
        None => Ok(lease),
        Some(AudioStreamFault::PermissionDenied) => Err(VoiceAudioError::PermissionDenied),
        Some(_) => Err(VoiceAudioError::DeviceUnavailable),
    }
}

/// An invalidated lease faults the worker; it never stops or mutates the media session itself.
pub(crate) struct GuardedAudioBridge<B> {
    inner: B,
    lease: AudioLease,
}
impl<B> GuardedAudioBridge<B> {
    pub(crate) fn new(inner: B, lease: AudioLease) -> Self {
        Self { inner, lease }
    }
}
impl<B: DesktopAudioBridge> DesktopAudioBridge for GuardedAudioBridge<B> {
    fn platform_fault(&self) -> Option<AudioStreamFault> {
        self.lease.fault().or_else(|| self.inner.platform_fault())
    }
    fn is_muted(&self) -> bool {
        self.inner.is_muted()
    }
    fn is_stopped(&self) -> bool {
        self.inner.is_stopped()
    }
    fn fail(&mut self, error: &DesktopAudioWorkerError) {
        self.inner.fail(error);
    }
    fn submit_capture(&mut self, frame: DesktopAudioCaptureFrame) -> bool {
        self.lease.fault().is_none() && self.inner.submit_capture(frame)
    }
    fn try_next_playout(&mut self) -> Option<DesktopAudioPlayoutFrame> {
        self.inner.try_next_playout()
    }
}

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-audio")
        .setup(|app, api| {
            let app = app.clone();
            let _ = ACTION.set(Arc::new(move |key, action, reset| {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(state) = app.try_state::<crate::state::DesktopState>() {
                        state.android_audio_action(key, action, reset).await;
                    }
                });
            }));
            let native = api.register_android_plugin("io.yappers.app", "AndroidAudioPlugin")?;
            CONTROL
                .set(Arc::new(Control(native)))
                .map_err(|_| std::io::Error::other("Android audio already registered"))?;
            Ok(())
        })
        // No JS command handler: permissions are requested only by a real voice/mic-test open.
        .build()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidAudioPlugin_nativeInitialize(
    env: JNIEnv<'_>,
    _: JObject<'_>,
    context: JObject<'_>,
) -> jboolean {
    let Ok(_lock) = CONTEXT_LOCK.lock() else {
        return JNI_FALSE;
    };
    if INITIALIZED.load(Ordering::Acquire) {
        return JNI_TRUE;
    }
    let Ok(vm) = env.get_java_vm() else {
        return JNI_FALSE;
    };
    let Ok(global) = env.new_global_ref(context) else {
        return JNI_FALSE;
    };
    let object = global.as_obj().as_raw();
    if CONTEXT.set(global).is_err() {
        return JNI_FALSE;
    }
    // SAFETY: one process-wide initialization under CONTEXT_LOCK. The VM and application
    // context are held for the process lifetime, including Activity recreation and CPAL threads.
    unsafe {
        ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), object.cast());
    }
    INITIALIZED.store(true, Ordering::Release);
    JNI_TRUE
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidAudioPlugin_nativeState(
    _: JNIEnv<'_>,
    _: JObject<'_>,
    foreground: jboolean,
    focus: jboolean,
    permission: jboolean,
) {
    let permitted = permission != JNI_FALSE;
    PERMITTED.store(permitted, Ordering::Release);
    let available = permitted && foreground != JNI_FALSE && focus != JNI_FALSE;
    if AVAILABLE.swap(available, Ordering::AcqRel) && !available {
        EPOCH.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revoked_permission_never_becomes_a_device_retry_success() {
        assert_eq!(
            lease_fault(false, true, 3, 3),
            Some(AudioStreamFault::PermissionDenied)
        );
    }
    #[test]
    fn a_background_or_focus_loss_invalidates_old_streams_even_after_resume() {
        assert_eq!(
            lease_fault(true, false, 3, 3),
            Some(AudioStreamFault::DeviceUnavailable)
        );
        assert_eq!(
            lease_fault(true, true, 3, 4),
            Some(AudioStreamFault::DeviceUnavailable)
        );
        assert_eq!(lease_fault(true, true, 4, 4), None);
    }
}
