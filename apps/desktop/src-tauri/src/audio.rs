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
    VoiceAudioStreams, VoiceDeviceSelection, VoiceTransmitGate,
};

/// Moves audio between the worker and a media handle, a voice channel's or a
/// DM call's. Capture counts as muted while the handle is muted or `gate`
/// holds it back (push-to-talk, plan slice V8), so the worker drains it
/// unsent either way.
struct HubDesktopAudioBridge {
    media: Arc<LiveAudioMediaHandle>,
    gate: Arc<VoiceTransmitGate>,
}

impl DesktopAudioBridge for HubDesktopAudioBridge {
    fn is_muted(&self) -> bool {
        self.media.is_muted() || !self.gate.transmits()
    }

    fn is_stopped(&self) -> bool {
        self.media.is_stopped()
    }

    fn stop(&mut self) {
        self.media.stop();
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
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(platform_voice_error)?;
        let worker = DesktopAudioWorker::spawn(streams, HubDesktopAudioBridge { media, gate })
            .map_err(worker_voice_error)?;
        Ok(Box::new(PlatformVoiceStreams { worker }))
    }

    fn open_mic_test(
        &self,
        selection: &VoiceDeviceSelection,
        tuning: VoiceTuning,
        hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
        let controls = Arc::new(MicTestControls::new(tuning, hearing));
        let bridge =
            MicTestBridge::new(Arc::clone(&controls)).map_err(|_| VoiceAudioError::Failed)?;
        let streams = DesktopAudioStreams::open(&AudioDeviceSelection {
            input_device_id: selection.input_device_id.clone(),
            output_device_id: selection.output_device_id.clone(),
        })
        .map_err(platform_voice_error)?;
        let worker = DesktopAudioWorker::spawn(streams, bridge).map_err(worker_voice_error)?;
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
        self.worker.shutdown().map_err(worker_voice_error)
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
        self.worker.shutdown().map_err(worker_voice_error)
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

fn worker_voice_error(error: DesktopAudioWorkerError) -> VoiceAudioError {
    match error {
        DesktopAudioWorkerError::StreamFault(fault) => fault_voice_error(fault),
        DesktopAudioWorkerError::Platform(error) => platform_voice_error(error),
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
                worker_voice_error(DesktopAudioWorkerError::StreamFault(fault)),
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
            worker_voice_error(DesktopAudioWorkerError::StreamFault(
                AudioStreamFault::DeviceBusy
            )),
            VoiceAudioError::DeviceBusy
        );
        assert_eq!(
            worker_voice_error(DesktopAudioWorkerError::Panicked),
            VoiceAudioError::Failed
        );
    }
}
