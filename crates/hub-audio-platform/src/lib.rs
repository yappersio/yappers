//! Desktop audio-device and sample-rate adapter boundary.

mod devices;
mod resampler;

pub use devices::{AudioDeviceCatalog, AudioDeviceCatalogError, AudioDeviceInfo};
pub use resampler::{MonoResampler, ResamplerError};
