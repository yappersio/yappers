use cpal::traits::{DeviceTrait, HostTrait};

/// The one device the iPhone lists: its voice-processing route, which only a
/// call or the microphone test opens (the app's own `ios_audio`).
pub const IOS_VOICE_PROCESSING_DEVICE_ID: &str = "ios-voice-processing";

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
                id: IOS_VOICE_PROCESSING_DEVICE_ID.to_owned(),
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

    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    ))]
    pub fn from_host<H: HostTrait>(host: &H) -> Result<Self, AudioDeviceCatalogError> {
        // The input "system default" opens: never a loopback the system default fell to.
        let default_input = default_microphone(host)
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

/// The microphone "system default" captures from: the host's default input unless it only
/// records what the computer plays (owner bug #41: a PC without a microphone whose default input
/// was Stereo Mix sent its own speakers on as speech), else the first real microphone listed;
/// `None` when there is none, and a call runs without one.
pub fn default_microphone<H: HostTrait>(host: &H) -> Option<H::Device> {
    let microphone = |device: &H::Device| {
        device.supports_input()
            && device
                .description()
                .is_ok_and(|description| !is_loopback_input(description.name()))
    };
    if let Some(device) = host.default_input_device().filter(microphone) {
        return Some(device);
    }
    let mut devices = host
        .input_devices()
        .ok()?
        .filter(microphone)
        .filter_map(|device| Some((device.id().ok()?.to_string(), device)))
        .collect::<Vec<_>>();
    devices.sort_by(|left, right| left.0.cmp(&right.0));
    devices.into_iter().next().map(|(_, device)| device)
}

/// Words in the names of capture devices that only record what the computer plays, not a
/// microphone: Stereo Mix in the languages Windows names it in, monitors of an output, virtual
/// cables and mixers. Matched in lower case.
const LOOPBACK_MARKS: &[&str] = &[
    "stereo mix",
    "stereomix",
    "what u hear",
    "wave out mix",
    "mixage st",
    "mezcla est",
    "missaggio stereo",
    "stereo kar\u{131}\u{15f}\u{131}m",
    "loopback",
    "monitor of",
    "cable output",
    "vb-audio",
    "voicemeeter",
    "blackhole",
    "soundflower",
    "virtual",
];

/// Whether a capture device named `name` only records what the computer plays (see
/// [`LOOPBACK_MARKS`]): listed and selectable, but never taken as the default microphone.
#[must_use]
pub fn is_loopback_input(name: &str) -> bool {
    let name = name.to_lowercase();
    LOOPBACK_MARKS.iter().any(|mark| name.contains(mark))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioDeviceCatalogError {
    #[error("desktop audio platform is unsupported on this target")]
    UnsupportedPlatform,
    #[error("audio device enumeration failed")]
    Enumeration,
}

#[cfg(test)]
mod tests {
    use super::is_loopback_input;

    #[test]
    fn loopback_inputs_are_told_from_microphones() {
        for name in [
            "Stereo Mix (Realtek(R) Audio)",
            "Stereo Kar\u{131}\u{15f}\u{131}m\u{131} (Realtek High Definition Audio)",
            "Stereomix (Realtek Audio)",
            "CABLE Output (VB-Audio Virtual Cable)",
            "Monitor of Built-in Audio Analog Stereo",
            "BlackHole 2ch",
            "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
        ] {
            assert!(is_loopback_input(name), "{name}");
        }
        for name in [
            "Microphone (Realtek(R) Audio)",
            "Mikrofon (USB Audio Device)",
            "MacBook Pro Microphone",
            "Headset Microphone (Jabra Evolve2 65)",
        ] {
            assert!(!is_loopback_input(name), "{name}");
        }
    }
}
