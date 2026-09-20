use std::sync::Arc;

use hub_app::{
    AudioCaptureFrame, AudioCaptureFrameError, HubAudioAuthority, LiveAudioMediaHandle,
    LiveAudioSessionReport, LiveAudioTransportError, MediaQueuePush, live_audio_media_channel,
    run_live_audio_session,
};
use hub_audio_platform::{
    AudioDeviceSelection, AudioPlatformError, DesktopAudioBridge, DesktopAudioCaptureFrame,
    DesktopAudioPlayoutFrame, DesktopAudioStreams, DesktopAudioWorker, DesktopAudioWorkerError,
    SelectedAudioDevices,
};
use hub_net::live_audio::LiveAudioSession;
use tokio::task::{JoinError, JoinHandle};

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
        let (media, io) = live_audio_media_channel()?;
        let media = Arc::new(media);
        let worker = DesktopAudioWorker::spawn(
            streams,
            HubDesktopAudioBridge {
                media: Arc::clone(&media),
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

struct HubDesktopAudioBridge {
    media: Arc<LiveAudioMediaHandle>,
}

impl DesktopAudioBridge for HubDesktopAudioBridge {
    fn is_muted(&self) -> bool {
        self.media.is_muted()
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
    #[error(transparent)]
    Capture(#[from] AudioCaptureFrameError),
}
