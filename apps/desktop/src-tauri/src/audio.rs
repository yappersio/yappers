use std::sync::Arc;

use hub_app::{
    AudioCaptureFrame, HubAudioAuthority, LiveAudioMediaHandle, LiveAudioSessionReport,
    LiveAudioTransportError, MediaQueuePush, live_audio_media_channel, run_live_audio_session,
};
use hub_audio_platform::{
    AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo, AudioDeviceSelection,
    AudioPlatformError, AudioStreamFault, DesktopAudioBridge, DesktopAudioCaptureFrame,
    DesktopAudioPlayoutFrame, DesktopAudioStreams, DesktopAudioWorker, DesktopAudioWorkerError,
    SelectedAudioDevices,
};
use hub_net::live_audio::LiveAudioSession;
use tokio::task::{JoinError, JoinHandle};

use crate::voice_audio::{
    VoiceAudioBackend, VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError, VoiceAudioStreams,
    VoiceDeviceSelection, VoiceTransmitGate,
};

pub struct DesktopLiveAudioSession {
    media: Arc<LiveAudioMediaHandle>,
    selected: SelectedAudioDevices,
    worker: Option<DesktopAudioWorker>,
    transport: Option<JoinHandle<Result<LiveAudioSessionReport, LiveAudioTransportError>>>,
}

impl DesktopLiveAudioSession {
    pub fn start(
        session: LiveAudioSession<HubAudioAuthority>,
        selection: &AudioDeviceSelection,
    ) -> Result<Self, DesktopLiveAudioError> {
        let streams = DesktopAudioStreams::open(selection)?;
        let selected = streams.selected_devices().clone();
        let (media, io) = live_audio_media_channel();
        let media = Arc::new(media);
        let worker = DesktopAudioWorker::spawn(
            streams,
            HubDesktopAudioBridge {
                media: Arc::clone(&media),
                gate: Arc::default(),
            },
        )?;
        let transport = tokio::spawn(run_live_audio_session(session, io));
        Ok(Self {
            media,
            selected,
            worker: Some(worker),
            transport: Some(transport),
        })
    }

    #[must_use]
    pub const fn selected_devices(&self) -> &SelectedAudioDevices {
        &self.selected
    }

    pub fn set_muted(&self, muted: bool) {
        self.media.set_muted(muted);
    }

    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.media.is_muted()
    }

    pub fn stop(&self) {
        self.media.stop();
    }

    pub async fn shutdown(mut self) -> Result<LiveAudioSessionReport, DesktopLiveAudioError> {
        self.media.stop();
        if let Some(worker) = self.worker.take() {
            worker.shutdown()?;
        }
        let transport = self
            .transport
            .take()
            .ok_or(DesktopLiveAudioError::Stopped)?;
        transport.await?.map_err(Into::into)
    }
}

impl Drop for DesktopLiveAudioSession {
    fn drop(&mut self) {
        self.media.stop();
        if let Some(transport) = self.transport.take() {
            transport.abort();
        }
    }
}

/// Moves audio between the worker and a media handle. Capture counts as muted
/// while the handle is muted or `gate` holds it back (push-to-talk, plan
/// slice V8), so the worker drains it unsent either way; a DIRECT call's gate
/// never holds anything back.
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

#[derive(Debug, thiserror::Error)]
pub enum DesktopLiveAudioError {
    #[error("desktop live-audio session is already stopped")]
    Stopped,
    #[error(transparent)]
    Platform(#[from] AudioPlatformError),
    #[error(transparent)]
    Worker(#[from] DesktopAudioWorkerError),
    #[error("desktop live-audio transport task failed: {0}")]
    Join(#[from] JoinError),
    #[error(transparent)]
    Transport(#[from] LiveAudioTransportError),
}

/// A voice channel's audio on Windows, macOS and Linux (plan slice V8): the
/// devices `hub-audio-platform` lists, opened as streams one audio worker
/// moves between the devices and the voice media.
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
