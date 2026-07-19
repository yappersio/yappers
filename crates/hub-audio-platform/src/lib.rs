//! Desktop audio-device and sample-rate adapter boundary.

#[cfg(target_os = "windows")]
mod callback_ring;
mod devices;
mod resampler;
#[cfg(target_os = "windows")]
mod streams;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
pub use resampler::{MonoResampler, ResamplerError};
#[cfg(target_os = "windows")]
pub use streams::{
    AudioCallbackReport, AudioDeviceSelection, AudioPlatformError, AudioStreamFault,
    DesktopAudioStreams, SelectedAudioDevices,
};
