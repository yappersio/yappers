#![cfg(target_os = "linux")]

#[test]
fn server_links_no_audio_or_gui_libraries() {
    let linked = std::process::Command::new("ldd")
        .env("LC_ALL", "C")
        .arg(env!("CARGO_BIN_EXE_yappers-server"))
        .output()
        .expect("inspect the Linux server binary");
    assert!(linked.status.success(), "{linked:?}");
    let libraries = String::from_utf8_lossy(&linked.stdout);
    for name in [
        "not found",
        "libasound",
        "libpulse",
        "libpipewire",
        "libjack",
        "libgtk",
        "libgdk",
        "libwebkit",
        "libX11",
        "libwayland",
    ] {
        assert!(!libraries.contains(name), "found {name} in {libraries}");
    }
}
