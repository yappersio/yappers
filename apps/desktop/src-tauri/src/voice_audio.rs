//! The audio devices a voice channel captures from and plays to (plan slice
//! V8), behind one small interface so the voice state never touches a device
//! itself: [`platform_voice_audio`] is `hub-audio-platform`'s Windows, macOS
//! and Linux capture and playback (see `audio.rs`) and unsupported on every
//! other platform, and tests hand the state a backend with no device at all.
//!
//! Opened streams feed a voice session's media handle: capture goes into it
//! while [`VoiceTransmitGate`] lets it through, and its playback mix comes
//! out of it. A device fault stops the streams but never the media handle:
//! the streams report it once on their [`VoiceStreamFault`], and
//! [`VoiceAudioStreams::shutdown`] reports it again, so their owner can
//! reopen devices on the same media while the call and its share go on.
//!
//! The microphone test (test round 1, T27) opens the same devices on no media
//! at all: [`VoiceAudioBackend::open_mic_test`] runs what the microphone
//! hears through the capture chain of a call and reports its level.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_app::{LiveAudioMediaHandle, MeterReading, VoiceTuning};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

/// One audio device the system offers, by the id a selection names it by.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )),
    allow(
        dead_code,
        reason = "only the Windows, macOS or Linux backend lists devices"
    )
)]
pub(crate) struct VoiceAudioDevice {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The system's default device of its direction.
    pub(crate) is_default: bool,
}

/// Every capture and every playback device the system offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )),
    allow(
        dead_code,
        reason = "only the Windows, macOS or Linux backend lists devices"
    )
)]
pub(crate) struct VoiceAudioDevices {
    pub(crate) inputs: Vec<VoiceAudioDevice>,
    pub(crate) outputs: Vec<VoiceAudioDevice>,
}

/// The devices a voice channel uses, by id; `None` follows the system
/// default of that direction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct VoiceDeviceSelection {
    pub(crate) input_device_id: Option<String>,
    pub(crate) output_device_id: Option<String>,
}

/// Why audio devices could not be listed, opened or kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )),
    allow(
        dead_code,
        reason = "only the Windows, macOS or Linux backend meets device faults"
    )
)]
pub(crate) enum VoiceAudioError {
    /// This platform has no voice audio yet.
    Unsupported,
    /// The selected device is gone, changed or unknown.
    DeviceUnavailable,
    /// The system refused access to the device.
    PermissionDenied,
    /// Another program holds the device.
    DeviceBusy,
    /// Anything else the audio stack reported.
    Failed,
}

impl VoiceAudioError {
    /// The stable code the bridge reports a media error under.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::DeviceUnavailable => "device_unavailable",
            Self::PermissionDenied => "permission_denied",
            Self::DeviceBusy => "device_busy",
            Self::Failed => "audio_failed",
        }
    }
}

/// The push-to-talk gate of this device's voice media: while push-to-talk is
/// on, capture is sent only while the gate is held open. It is local only --
/// it never changes presence and is never a mute -- so it is read by the
/// capture path alone, lock-free.
#[derive(Debug, Default)]
pub(crate) struct VoiceTransmitGate {
    idle_reset: std::sync::atomic::AtomicU64,
    push_to_talk: AtomicBool,
    held: AtomicBool,
}

impl VoiceTransmitGate {
    pub(crate) fn reset_idle(&self) {
        self.idle_reset.fetch_add(1, Ordering::AcqRel);
    }
    #[cfg_attr(not(target_os = "android"), allow(dead_code))] // Android idle-mute only.
    pub(crate) fn idle_reset(&self) -> u64 {
        self.idle_reset.load(Ordering::Acquire)
    }
    pub(crate) fn push_to_talk(&self) -> bool {
        self.push_to_talk.load(Ordering::Acquire)
    }

    /// Turns push-to-talk on or off; the gate closes either way.
    pub(crate) fn set_push_to_talk(&self, push_to_talk: bool) {
        self.held.store(false, Ordering::Release);
        self.push_to_talk.store(push_to_talk, Ordering::Release);
    }

    pub(crate) fn held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    pub(crate) fn set_held(&self, held: bool) {
        self.held.store(held, Ordering::Release);
    }

    /// Whether capture is sent now: always without push-to-talk, only while
    /// the gate is held with it.
    pub(crate) fn transmits(&self) -> bool {
        !self.push_to_talk() || self.held()
    }
}

/// Where opened streams report the fault that stopped them, once; dropped
/// unsent when they stop for any other reason.
pub(crate) type VoiceStreamFault = oneshot::Sender<VoiceAudioError>;

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VoiceAudioPurpose {
    Space,
    Direct,
    /// The settings microphone test; only the phones route it natively.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    MicrophoneTest,
}
/// Native elapsed time and actual encoded-speech activity; independent of JS/background timers.
#[cfg(target_os = "android")]
pub(crate) use crate::voice_idle::VoiceIdlePolicy;
pub(crate) fn next_audio_session() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Lists and opens audio devices (see the module doc). Both may block on the
/// system's audio stack, so callers run them on a blocking thread.
pub(crate) trait VoiceAudioBackend: Send + Sync {
    fn open_with_purpose(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
        _purpose: VoiceAudioPurpose,
        _session: u64,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
        self.open(selection, media, gate, fault)
    }
    fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError>;

    /// Opens `selection`'s devices and starts moving audio between them and
    /// `media`, capture passing only while `gate` transmits. A fault that
    /// stops them later goes to `fault`; `media` runs on.
    fn open(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError>;

    /// Opens `selection`'s devices for the microphone test: what the
    /// microphone hears goes through a voice call's capture chain tuned as
    /// `tuning` says, its level can be read, and while `hearing` the
    /// processed capture plays on the speaker. No voice media is involved.
    fn open_mic_test(
        &self,
        selection: &VoiceDeviceSelection,
        tuning: VoiceTuning,
        hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError>;
}

/// Devices a backend opened, moving audio until shut down, until a fault,
/// or until their media stops.
pub(crate) trait VoiceAudioStreams: Send {
    /// Stops the streams, leaving the media handle as it is, and reports the
    /// fault that stopped them first, if one did. Blocks until they stopped.
    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError>;
}

/// Devices a backend opened for the microphone test, running until shut
/// down or until a fault. Everything but `shutdown` answers at once.
pub(crate) trait MicTestStreams: Send {
    /// Retunes the test's capture chain from its next frame.
    fn set_tuning(&self, tuning: VoiceTuning);

    /// Starts or stops playing the processed capture on the speaker.
    fn set_hearing(&self, hearing: bool);

    /// The capture level since the last look (one reader).
    fn read_level(&self) -> MeterReading;

    /// Whether the streams stopped by themselves: a device fault.
    fn is_stopped(&self) -> bool;

    /// Stops the streams and reports the fault that stopped them first, if
    /// one did. Blocks until they stopped.
    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError>;
}

/// This platform's voice audio.
pub(crate) fn platform_voice_audio() -> Arc<dyn VoiceAudioBackend> {
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    ))]
    {
        Arc::new(crate::audio::PlatformVoiceAudio)
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )))]
    {
        Arc::new(UnsupportedVoiceAudio)
    }
}

/// Voice audio where `hub-audio-platform` has no devices yet.
#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
)))]
struct UnsupportedVoiceAudio;

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
)))]
impl VoiceAudioBackend for UnsupportedVoiceAudio {
    fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
        Err(VoiceAudioError::Unsupported)
    }

    fn open(
        &self,
        _selection: &VoiceDeviceSelection,
        _media: Arc<LiveAudioMediaHandle>,
        _gate: Arc<VoiceTransmitGate>,
        _fault: VoiceStreamFault,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
        Err(VoiceAudioError::Unsupported)
    }

    fn open_mic_test(
        &self,
        _selection: &VoiceDeviceSelection,
        _tuning: VoiceTuning,
        _hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
        Err(VoiceAudioError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_transmits_only_while_the_gate_is_held() {
        let gate = VoiceTransmitGate::default();
        assert!(gate.transmits(), "without push-to-talk capture is sent");
        gate.set_push_to_talk(true);
        assert!(!gate.transmits());
        gate.set_held(true);
        assert!(gate.transmits());
        gate.set_held(false);
        assert!(!gate.transmits());
        gate.set_held(true);
        gate.set_push_to_talk(false);
        assert!(gate.transmits());
        assert!(!gate.held(), "turning push-to-talk off closes the gate");
    }

    #[test]
    fn a_selection_reads_back_what_it_wrote_and_defaults_missing_fields() {
        let selection = VoiceDeviceSelection {
            input_device_id: Some("mic".to_owned()),
            output_device_id: None,
        };
        let written = serde_json::to_string(&selection).unwrap();
        assert_eq!(
            serde_json::from_str::<VoiceDeviceSelection>(&written).unwrap(),
            selection
        );
        assert_eq!(
            serde_json::from_str::<VoiceDeviceSelection>("{}").unwrap(),
            VoiceDeviceSelection::default()
        );
    }
}
