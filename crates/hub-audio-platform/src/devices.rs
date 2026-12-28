use cpal::{
    DeviceType, InterfaceType,
    traits::{DeviceTrait, HostTrait},
};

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
                let description = device.description().ok()?;
                #[cfg(target_os = "android")]
                if !android_call_device(description.device_type(), description.interface_type()) {
                    return None;
                }
                let name = description.name().to_owned();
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

/// Whether an Android audio device is a microphone or output a call can use.
/// Tuners, remote submixes and virtual devices are out; cpal names most
/// call devices by type, and the ones it leaves `Unknown` (USB, A2DP,
/// line, HDMI and network audio) keep their interface. Telephony, echo
/// references and buses have neither a usable type nor interface.
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
fn android_call_device(device_type: DeviceType, interface_type: InterfaceType) -> bool {
    match device_type {
        DeviceType::Speaker
        | DeviceType::Microphone
        | DeviceType::Headphones
        | DeviceType::Headset
        | DeviceType::Earpiece
        | DeviceType::Handset
        | DeviceType::HearingAid
        | DeviceType::Dock => true,
        DeviceType::Tuner | DeviceType::Virtual => false,
        _ => matches!(
            interface_type,
            InterfaceType::Usb
                | InterfaceType::Bluetooth
                | InterfaceType::Line
                | InterfaceType::Hdmi
                | InterfaceType::Network
        ),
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
    use super::{android_call_device, is_loopback_input};
    use cpal::{DeviceType, InterfaceType};

    #[test]
    fn android_call_devices_leave_out_tuners_virtual_telephony_and_echo_reference() {
        for (device_type, interface_type, usable) in [
            (DeviceType::Microphone, InterfaceType::BuiltIn, true),
            (DeviceType::Speaker, InterfaceType::BuiltIn, true),
            (DeviceType::Headset, InterfaceType::Bluetooth, true),
            (DeviceType::Headphones, InterfaceType::Unknown, true),
            (DeviceType::Earpiece, InterfaceType::BuiltIn, true),
            (DeviceType::Unknown, InterfaceType::Usb, true),
            (DeviceType::Unknown, InterfaceType::Bluetooth, true),
            (DeviceType::Tuner, InterfaceType::Unknown, false),
            (DeviceType::Virtual, InterfaceType::Virtual, false),
            (DeviceType::Unknown, InterfaceType::Unknown, false),
        ] {
            assert_eq!(
                android_call_device(device_type, interface_type),
                usable,
                "{device_type:?} {interface_type:?}"
            );
        }
    }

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
