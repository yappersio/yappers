//! Real-hardware smoke tests for the desktop audio device layer (plan slice
//! V7). These need an actual input and output device and are `#[ignore]`d by
//! default; run with:
//!   cargo test -p hub-audio-platform --test device_smoke -- --ignored --nocapture
#![cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]

use std::{thread, time::Duration};

use hub_audio_platform::{AudioDeviceCatalog, AudioDeviceSelection, DesktopAudioStreams};

#[test]
#[ignore = "requires a real audio input and output device"]
fn lists_real_devices() {
    let catalog = AudioDeviceCatalog::system_default().unwrap();
    for device in &catalog.devices {
        println!(
            "device id={} name={} input={} output={} default_input={} default_output={}",
            device.id,
            device.name,
            device.supports_input,
            device.supports_output,
            device.default_input,
            device.default_output,
        );
    }
    assert!(
        catalog.devices.iter().any(|device| device.supports_input),
        "at least one input device"
    );
    assert!(
        catalog.devices.iter().any(|device| device.supports_output),
        "at least one output device"
    );
}

#[test]
#[ignore = "requires a real audio input and output device"]
fn default_devices_open_and_produce_callbacks() {
    let streams = DesktopAudioStreams::open(&AudioDeviceSelection::default()).unwrap();
    let selected = streams.selected_devices().clone();
    println!(
        "input {} at {} Hz, {} channel(s), format {:?}",
        selected.input_device_id.as_deref().unwrap_or("none"),
        selected.input_sample_rate_hz,
        selected.input_channels,
        selected.input_sample_format,
    );
    println!(
        "output {} at {} Hz, {} channel(s), format {:?}",
        selected.output_device_id,
        selected.output_sample_rate_hz,
        selected.output_channels,
        selected.output_sample_format,
    );

    streams.start().unwrap();
    thread::sleep(Duration::from_secs(2));
    let fault = streams.fault();
    let captured = streams.drain_capture(usize::MAX);
    let report = streams.callback_report();
    streams.pause().unwrap();

    println!(
        "captured {} sample(s) in 2s; callback report {report:?}; fault {fault:?}",
        captured.len(),
    );
    assert_eq!(fault, None, "no device fault during the run");
    assert!(!captured.is_empty(), "the input callback ran at least once");
}
