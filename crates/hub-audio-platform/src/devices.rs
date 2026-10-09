#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
use cpal::traits::{DeviceTrait, HostTrait};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub supports_input: bool,
    pub supports_output: bool,
    pub default_input: bool,
    pub default_output: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AudioDeviceCatalog {
    pub devices: Vec<AudioDeviceInfo>,
}

impl AudioDeviceCatalog {
    #[cfg(target_os = "ios")]
    pub fn system_default() -> Result<Self, AudioDeviceCatalogError> {
        Ok(Self {
            devices: vec![AudioDeviceInfo {
                id: "ios-voice-processing".to_owned(),
                name: "iPhone audio".to_owned(),
                supports_input: true,
                supports_output: true,
                default_input: true,
                default_output: true,
            }],
        })
    }
    #[cfg(target_os = "android")]
    pub fn android_device_number(value: &str) -> Result<i32, AudioDeviceCatalogError> {
        let id: cpal::DeviceId = value
            .parse()
            .map_err(|_| AudioDeviceCatalogError::Enumeration)?;
        if id.host() != cpal::HostId::AAudio {
            return Err(AudioDeviceCatalogError::Enumeration);
        }
        id.id()
            .parse()
            .map_err(|_| AudioDeviceCatalogError::Enumeration)
    }
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    ))]
    pub fn system_default() -> Result<Self, AudioDeviceCatalogError> {
        Self::from_host(&cpal::default_host())
    }

    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )))]
    pub fn system_default() -> Result<Self, AudioDeviceCatalogError> {
        Err(AudioDeviceCatalogError::UnsupportedPlatform)
    }

    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    ))]
    pub fn from_host<H: HostTrait>(host: &H) -> Result<Self, AudioDeviceCatalogError> {
        let default_input = host
            .default_input_device()
            .and_then(|device| device.id().ok())
            .map(|id| id.to_string());
        let default_output = host
            .default_output_device()
            .and_then(|device| device.id().ok())
            .map(|id| id.to_string());
        let mut devices = host
            .devices()
            .map_err(|_| AudioDeviceCatalogError::Enumeration)?
            .filter_map(|device| {
                let id = device.id().ok()?.to_string();
                let name = device.description().ok()?.name().to_owned();
                Some(AudioDeviceInfo {
                    supports_input: device.supports_input(),
                    supports_output: device.supports_output(),
                    default_input: default_input.as_deref() == Some(id.as_str()),
                    default_output: default_output.as_deref() == Some(id.as_str()),
                    id,
                    name,
                })
            })
            .collect::<Vec<_>>();
        devices.sort_by(|left, right| left.id.cmp(&right.id));
        devices.dedup_by(|left, right| left.id == right.id);
        Ok(Self { devices })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioDeviceCatalogError {
    #[error("desktop audio platform is unsupported on this target")]
    UnsupportedPlatform,
    #[error("audio device enumeration failed")]
    Enumeration,
}
