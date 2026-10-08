//! Private Android permission/lifecycle adapter for the existing CPAL audio worker.
//! Samples stay in Rust. JNI carries context pointers and availability flags only.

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
    Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

static CONTEXT: OnceLock<GlobalRef> = OnceLock::new();
static CONTEXT_LOCK: Mutex<()> = Mutex::new(());
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static PERMITTED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(1);
static CONTROL: OnceLock<Arc<dyn NativeControl>> = OnceLock::new();

trait NativeControl: Send + Sync {
    fn acquire(&self) -> Result<(), VoiceAudioError>;
    fn release(&self);
}

struct Control<R: Runtime>(PluginHandle<R>);
#[derive(Serialize)]
struct EmptyRequest {}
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
    fn acquire(&self) -> Result<(), VoiceAudioError> {
        let response: StatusResponse = self
            .0
            .run_mobile_plugin("acquire", EmptyRequest {})
            .map_err(|_| VoiceAudioError::Failed)?;
        match response.status {
            NativeStatus::Granted => Ok(()),
            NativeStatus::PermissionDenied => Err(VoiceAudioError::PermissionDenied),
            NativeStatus::DeviceUnavailable => Err(VoiceAudioError::DeviceUnavailable),
            NativeStatus::DeviceBusy => Err(VoiceAudioError::DeviceBusy),
            NativeStatus::AudioFailed => Err(VoiceAudioError::Failed),
        }
    }
    fn release(&self) {
        let result: Result<EmptyResponse, _> = self.0.run_mobile_plugin("release", EmptyRequest {});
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
}
impl Drop for AudioLease {
    fn drop(&mut self) {
        self.control.release();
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
    fn fault(&self) -> Option<AudioStreamFault> {
        lease_fault(
            PERMITTED.load(Ordering::Acquire),
            AVAILABLE.load(Ordering::Acquire),
            self.epoch,
            EPOCH.load(Ordering::Acquire),
        )
    }
}

pub(crate) fn acquire() -> Result<AudioLease, VoiceAudioError> {
    ensure_initialized()?;
    let control = CONTROL
        .get()
        .ok_or(VoiceAudioError::DeviceUnavailable)?
        .clone();
    control.acquire()?;
    let lease = AudioLease {
        control,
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
        .setup(|_, api| {
            let native = api.register_android_plugin("computer.iroh.hub", "AndroidAudioPlugin")?;
            CONTROL
                .set(Arc::new(Control(native)))
                .map_err(|_| std::io::Error::other("Android audio already registered"))?;
            Ok(())
        })
        // No JS command handler: permissions are requested only by a real voice/mic-test open.
        .build()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_computer_iroh_hub_AndroidAudioPlugin_nativeInitialize(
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
pub extern "system" fn Java_computer_iroh_hub_AndroidAudioPlugin_nativeState(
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
