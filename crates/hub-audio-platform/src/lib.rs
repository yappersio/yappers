//! Desktop audio-device and sample-rate adapter boundary. The device layer
//! (this module's `cpal`-backed pieces) supports Windows, macOS, Linux and Android 8+;
//! every other target sees only the unsupported-platform errors below. The
//! capture of what the system plays, for a screen share's sound, is
//! Windows's process loopback and macOS's process tap (`system_audio`).

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod callback_ring;
mod devices;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod mic_test;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod native_buffers;
mod pipeline;
mod resampler;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod streams;
mod system_audio;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub use mic_test::{MicTestBridge, MicTestControls};
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub use native_buffers::{NativeAudioBuffers, NativeBufferSlots};
pub use pipeline::{AudioPipelineError, AudioPipelineReport, DesktopAudioPipeline};
pub use resampler::{MonoResampler, ResamplerError};
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioPlatformError, AudioSampleFormat,
    AudioStreamFault, DesktopAudioStreams, SelectedAudioDevices,
};
pub use system_audio::{SystemAudioCapture, SystemAudioError, SystemAudioFrame, SystemAudioSink};
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub use worker::{
    AudioWorkerStreams, DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame,
    DesktopAudioWorker, DesktopAudioWorkerError,
};

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod worker;
