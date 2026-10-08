use std::sync::Arc;

use hub_app::{AudioCaptureFrame, LiveAudioMediaHandle, MediaQueuePush, MeterReading, VoiceTuning};
use hub_audio_platform::{
    AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo, AudioDeviceSelection,
    AudioPlatformError, AudioStreamFault, DesktopAudioBridge, DesktopAudioCaptureFrame,
    DesktopAudioPlayoutFrame, DesktopAudioStreams, DesktopAudioWorker, DesktopAudioWorkerError,
    MicTestBridge, MicTestControls,
};

use crate::voice_audio::{
    MicTestStreams, VoiceAudioBackend, VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError,
    VoiceAudioStreams, VoiceDeviceSelection, VoiceStreamFault, VoiceTransmitGate,
};

/// Moves audio between the worker and a media handle, a voice channel's or a
/// DM call's. Capture counts as muted while the handle is muted or `gate`
/// holds it back (push-to-talk, plan slice V8), so the worker drains it
/// unsent either way. A worker that fails reports why on `fault` and leaves
/// the media running: a lost device never ends the call or its share.
struct HubDesktopAudioBridge {
    media: Arc<LiveAudioMediaHandle>,
    gate: Arc<VoiceTransmitGate>,
    fault: Option<VoiceStreamFault>,
}

impl DesktopAudioBridge for HubDesktopAudioBridge {
    fn is_muted(&self) -> bool {
        self.media.is_muted() || !self.gate.transmits()
    }

    fn is_stopped(&self) -> bool {
        self.media.is_stopped()
    }

    fn fail(&mut self, error: &DesktopAudioWorkerError) {
        if let Some(fault) = self.fault.take() {
            let _ = fault.send(worker_voice_error(error));
        }
    }

    fn submit_capture(&mut self, frame: DesktopAudioCaptureFrame) -> bool {
        let (pcm, timestamp, discontinuous) = frame.into_parts();
        let Ok(frame) = AudioCaptureFrame::new(pcm, timestamp) else {
            return false;
        };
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

impl VoiceAudioBackend for PlatformVoiceAudio {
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
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
        #[cfg(target_os = "android")]
        if media.is_stopped() {
            return Err(VoiceAudioError::DeviceUnavailable);
        }
        #[cfg(target_os = "android")]
        let lease = crate::android_audio::acquire()?;
        #[cfg(target_os = "android")]
        if media.is_stopped() {
            return Err(VoiceAudioError::DeviceUnavailable);
        }
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(platform_voice_error)?;
        let bridge = HubDesktopAudioBridge {
            media,
            gate,
            fault: Some(fault),
        };
        #[cfg(target_os = "android")]
        let bridge = crate::android_audio::GuardedAudioBridge::new(bridge, lease);
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_error(&error))?;
        Ok(Box::new(PlatformVoiceStreams { worker }))
    }

    fn open_mic_test(
        &self,
        selection: &VoiceDeviceSelection,
        tuning: VoiceTuning,
        hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
        #[cfg(target_os = "android")]
        let lease = crate::android_audio::acquire()?;
        let controls = Arc::new(MicTestControls::new(tuning, hearing));
        let bridge =
            MicTestBridge::new(Arc::clone(&controls)).map_err(|_| VoiceAudioError::Failed)?;
        #[cfg(target_os = "android")]
        let bridge = crate::android_audio::GuardedAudioBridge::new(bridge, lease);
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(platform_voice_error)?;
        let worker = DesktopAudioWorker::spawn(streams, bridge)
            .map_err(|error| worker_voice_error(&error))?;
        Ok(Box::new(PlatformMicTest { controls, worker }))
    }
}

/// A voice channel's open devices on Windows, macOS and Linux: their audio
/// worker.
struct PlatformVoiceStreams {
    worker: DesktopAudioWorker,
}

impl VoiceAudioStreams for PlatformVoiceStreams {
    fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError> {
        self.worker
            .shutdown()
            .map_err(|error| worker_voice_error(&error))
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

fn platform_voice_error(error: AudioPlatformError) -> VoiceAudioError {
    match error {
        AudioPlatformError::DeviceId | AudioPlatformError::DeviceUnavailable => {
            VoiceAudioError::DeviceUnavailable
        }
        AudioPlatformError::Configuration | AudioPlatformError::UnsupportedFormat => {
            VoiceAudioError::Failed
        }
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
        | DesktopAudioWorkerError::Pipeline(_) => VoiceAudioError::Failed,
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
    use super::*;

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
        assert_eq!(reported.try_recv(), Ok(VoiceAudioError::DeviceUnavailable));
    }
}
