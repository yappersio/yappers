//! Desktop audio-device and sample-rate adapter boundary. The device layer
//! (this module's `cpal`-backed pieces) supports Windows, macOS, Linux and Android 8+;
//! every other target sees only the unsupported-platform errors below. The
//! capture of what the system plays, for a screen share's sound, is
//! Windows's process loopback and macOS's process tap (`system_audio`).

mod callback_ring;
mod device_watch;
mod devices;
#[cfg(test)]
mod echo_bench;
mod echo_reference;
mod mic_test;
mod native_buffers;
mod pipeline;
mod resampler;
mod streams;
mod system_audio;
mod system_tap;

pub use device_watch::AudioDeviceWatch;
pub use devices::{
    AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo, IOS_VOICE_PROCESSING_DEVICE_ID,
    is_loopback_input,
};
pub use mic_test::{MicTestBridge, MicTestControls};
pub use native_buffers::{NativeAudioBuffers, NativeBufferSlots};
pub use pipeline::{AudioPipelineError, AudioPipelineReport, DesktopAudioPipeline};
pub use resampler::{MonoResampler, ResamplerError};
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioDirection, AudioFailureCause,
    AudioFailureDetail, AudioFailureSlot, AudioOpenError, AudioPlatformError, AudioSampleFormat,
    AudioStreamFault, DesktopAudioStreams, SelectedAudioDevices,
};
pub use system_audio::{SystemAudioCapture, SystemAudioError, SystemAudioFrame, SystemAudioSink};
pub use worker::{
    AudioWorkerStreams, DesktopAudioBridge, DesktopAudioCaptureFrame, DesktopAudioPlayoutFrame,
    DesktopAudioWorker, DesktopAudioWorkerError,
};

mod worker;
