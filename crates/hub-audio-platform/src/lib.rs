//! Desktop audio-device and sample-rate adapter boundary.

#[cfg(target_os = "windows")]
mod callback_ring;
mod devices;
mod pipeline;
mod resampler;
#[cfg(target_os = "windows")]
mod streams;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
pub use pipeline::{AudioPipelineError, AudioPipelineReport, DesktopAudioPipeline};
pub use resampler::{MonoResampler, ResamplerError};
#[cfg(target_os = "windows")]
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioPlatformError, AudioStreamFault,
    DesktopAudioStreams, SelectedAudioDevices,
};
#[cfg(target_os = "windows")]
pub use worker::{
    DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame, DesktopAudioWorker,
    DesktopAudioWorkerError,
};

#[cfg(target_os = "windows")]
mod worker;
