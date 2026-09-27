//! Desktop audio-device and sample-rate adapter boundary. The device layer
//! (this module's `cpal`-backed pieces) supports Windows, macOS and Linux;
//! every other target sees only the unsupported-platform errors below.

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod callback_ring;
mod devices;
mod pipeline;
mod resampler;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod streams;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
pub use pipeline::{AudioPipelineError, AudioPipelineReport, DesktopAudioPipeline};
pub use resampler::{MonoResampler, ResamplerError};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioPlatformError, AudioSampleFormat,
    AudioStreamFault, DesktopAudioStreams, SelectedAudioDevices,
};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use worker::{
    DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame, DesktopAudioWorker,
    DesktopAudioWorkerError,
};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod worker;
