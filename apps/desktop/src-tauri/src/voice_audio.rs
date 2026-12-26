//! The audio devices a voice channel captures from and plays to (plan slice
//! V8), behind one small interface so the voice state never touches a device
//! itself. Only the GUI builds [`platform_voice_audio`] with native devices.
//! The server has none and the swarm supplies its own synthetic backend.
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
#[cfg(feature = "gui")]
use hub_audio_platform::{AudioFailureCause, AudioFailureDetail};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

/// One audio device the system offers, by the id a selection names it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoiceAudioDevice {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The system's default device of its direction.
    pub(crate) is_default: bool,
}

/// Every capture and every playback device the system offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
pub(crate) enum VoiceAudioError {
    /// This platform has no voice audio yet.
    Unsupported,
    /// The selected device is gone, changed or unknown.
    DeviceUnavailable,
    /// The system refused access to the device.
    PermissionDenied,
    /// Another program holds the device.
    DeviceBusy,
    /// The device offers no format or sample rate voice opens.
    UnsupportedFormat,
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
            Self::UnsupportedFormat => "unsupported_format",
            Self::Failed => "audio_failed",
        }
    }

    /// The error a classified backend cause reads as.
    #[cfg(feature = "gui")]
    pub(crate) const fn of_cause(cause: AudioFailureCause) -> Self {
        match cause {
            AudioFailureCause::Busy => Self::DeviceBusy,
            AudioFailureCause::NotFound => Self::DeviceUnavailable,
            AudioFailureCause::PermissionDenied => Self::PermissionDenied,
            AudioFailureCause::UnsupportedFormat => Self::UnsupportedFormat,
            AudioFailureCause::Unknown => Self::Failed,
        }
    }
}

/// Devices that did not open or that stopped: the classified error a UI shows, and, where the
/// backend said more, what failed in full for the log (`AudioFailureDetail`: the device, its
/// direction, whether it was chosen, and the backend's own error kind and message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoiceAudioFailure {
    pub(crate) error: VoiceAudioError,
    #[cfg(feature = "gui")]
    pub(crate) detail: Option<AudioFailureDetail>,
}

impl VoiceAudioFailure {
    /// A failure the backend said nothing more of.
    pub(crate) const fn plain(error: VoiceAudioError) -> Self {
        Self {
            error,
            #[cfg(feature = "gui")]
            detail: None,
        }
    }

    /// A failure with what the backend told of it; its cause classifies the error.
    #[cfg(feature = "gui")]
    pub(crate) fn detailed(detail: AudioFailureDetail) -> Self {
        Self {
            error: VoiceAudioError::of_cause(detail.cause),
            detail: Some(detail),
        }
    }
}

impl From<VoiceAudioError> for VoiceAudioFailure {
    fn from(error: VoiceAudioError) -> Self {
        Self::plain(error)
    }
}

impl std::fmt::Display for VoiceAudioFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.error.code())?;
        #[cfg(feature = "gui")]
        if let Some(detail) = &self.detail {
            write!(formatter, " ({detail})")?;
        }
        Ok(())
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
pub(crate) type VoiceStreamFault = oneshot::Sender<VoiceAudioFailure>;

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VoiceAudioPurpose {
    Space,
    Direct,
    /// The settings microphone test; only the phones route it natively.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    MicrophoneTest,
}
pub(crate) fn next_audio_session() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Whether the echo canceller takes the whole system's sound as its reference on this platform,
/// so other apps' sound on the speakers does not leave through the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Each platform makes one of them.
pub(crate) enum SystemEcho {
    /// It cannot.
    Never,
    /// By itself: the system asks for nothing.
    Always,
    /// Once the person turns it on: the system asks them for permission, and no public call
    /// tells whether they gave it already.
    Asked,
}

/// Lists and opens audio devices (see the module doc). Both may block on the
/// system's audio stack, so callers run them on a blocking thread.
pub(crate) trait VoiceAudioBackend: Send + Sync {
    /// How the whole system's sound is had for the echo canceller here.
    fn system_echo(&self) -> SystemEcho {
        SystemEcho::Never
    }
    fn open_with_purpose(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
        _purpose: VoiceAudioPurpose,
        _session: u64,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        self.open(selection, media, gate, fault)
    }
    fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError>;

    /// Watches the system's audio devices: `on_change` runs, on a system thread, at every
    /// device added, removed or changed, until the returned watch drops. A call's kept devices
    /// try again at once on it. `None` where the backend watches nothing (the web view's
    /// `devicechange` reports changes there).
    fn watch_devices(&self, _on_change: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send>> {
        None
    }

    /// Opens `selection`'s devices and starts moving audio between them and
    /// `media`, capture passing only while `gate` transmits. A fault that
    /// stops them later goes to `fault`; `media` runs on.
    fn open(
        &self,
        selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure>;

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

    /// Plays `frames` once on `selection`'s output, opening no microphone:
    /// a soundboard preview outside a call (design 4.6), on the desktops and
    /// the phones alike. A backend without an output is `Unsupported`.
    fn open_sound_preview(
        &self,
        _selection: &VoiceDeviceSelection,
        _frames: Vec<Vec<i16>>,
    ) -> Result<Box<dyn SoundPreviewStreams>, VoiceAudioError> {
        Err(VoiceAudioError::Unsupported)
    }
}

/// An output a sound preview opened, playing until its clip ends or it is
/// shut down.
pub(crate) trait SoundPreviewStreams: Send {
    /// Stops the output at once. Blocks until it stopped.
    fn shutdown(self: Box<Self>);
}

/// Devices a backend opened, moving audio until shut down, until a fault,
/// or until their media stops.
pub(crate) trait VoiceAudioStreams: Send {
    /// Stops the streams, leaving the media handle as it is, and reports the
    /// fault that stopped them first, if one did. Blocks until they stopped.
    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError>;

    /// Whether a microphone captures: the system default may find none, and the call is then
    /// heard while this device stays silent.
    fn has_microphone(&self) -> bool {
        true
    }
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
#[cfg(feature = "gui")]
pub(crate) fn platform_voice_audio() -> Arc<dyn VoiceAudioBackend> {
    Arc::new(crate::audio::PlatformVoiceAudio)
}

/// Shared account state requires a backend even in a process with no devices.
#[cfg(not(feature = "gui"))]
pub(crate) fn platform_voice_audio() -> Arc<dyn VoiceAudioBackend> {
    struct Headless;

    impl VoiceAudioBackend for Headless {
        fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
            Err(VoiceAudioError::Unsupported)
        }

        fn open(
            &self,
            _: &VoiceDeviceSelection,
            _: Arc<LiveAudioMediaHandle>,
            _: Arc<VoiceTransmitGate>,
            _: VoiceStreamFault,
        ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
            Err(VoiceAudioError::Unsupported.into())
        }

        fn open_mic_test(
            &self,
            _: &VoiceDeviceSelection,
            _: VoiceTuning,
            _: bool,
        ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
            Err(VoiceAudioError::Unsupported)
        }
    }

    Arc::new(Headless)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "gui"))]
    #[test]
    fn headless_accounts_have_no_audio_devices() {
        let backend = platform_voice_audio();
        assert_eq!(backend.devices(), Err(VoiceAudioError::Unsupported));
        assert!(backend.watch_devices(Box::new(|| {})).is_none());
        assert!(matches!(
            backend.open_sound_preview(&VoiceDeviceSelection::default(), Vec::new()),
            Err(VoiceAudioError::Unsupported)
        ));
    }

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
