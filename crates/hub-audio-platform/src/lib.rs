//! Desktop audio-device and sample-rate adapter boundary. The device layer
//! (this module's `cpal`-backed pieces) supports Windows, macOS and Linux;
//! every other target sees only the unsupported-platform errors below. The
//! capture of what the system plays, for a screen share's sound, is Windows
//! only (`system_audio`); on macOS the desktop's native screen capture
//! carries the sound and cuts it with [`FrameAssembler`].

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod callback_ring;
mod devices;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod mic_test;
mod pipeline;
mod resampler;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod streams;
mod system_audio;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use mic_test::{MicTestBridge, MicTestControls};
pub use pipeline::{AudioPipelineError, AudioPipelineReport, DesktopAudioPipeline};
pub use resampler::{MonoResampler, ResamplerError};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioPlatformError, AudioSampleFormat,
    AudioStreamFault, DesktopAudioStreams, SelectedAudioDevices,
};
#[cfg(target_os = "macos")]
pub use system_audio::FrameAssembler;
pub use system_audio::{SystemAudioCapture, SystemAudioError, SystemAudioFrame, SystemAudioSink};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use worker::{
    DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame, DesktopAudioWorker,
    DesktopAudioWorkerError,
};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod worker;
