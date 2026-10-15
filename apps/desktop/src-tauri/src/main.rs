#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Threads the app and its libraries spawn get 8 MiB of stack unless the caller chose a size
    // (see build.rs and `install_async_runtime`).
    if std::env::var_os("RUST_MIN_STACK").is_none() {
        // SAFETY: the process is still single-threaded; no thread exists yet that could read
        // the environment concurrently.
        unsafe { std::env::set_var("RUST_MIN_STACK", "8388608") };
    }
    #[cfg(target_os = "linux")]
    disable_nvidia_wayland_explicit_sync();
    hub_desktop_lib::run();
}

/// On a tested RTX 5080 Wayland system WebKitGTK exits with `Error 71
/// (Protocol error)` unless NVIDIA explicit sync is off; Tauri's Linux graphics
/// guide names this variable as the fix. A caller's own value always wins.
#[cfg(target_os = "linux")]
fn disable_nvidia_wayland_explicit_sync() {
    const VARIABLE: &str = "__NV_DISABLE_EXPLICIT_SYNC";
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    let nvidia = std::path::Path::new("/proc/driver/nvidia/version").exists();
    if wayland && nvidia && std::env::var_os(VARIABLE).is_none() {
        // SAFETY: the process is still single-threaded; no thread exists yet
        // that could read the environment concurrently.
        unsafe { std::env::set_var(VARIABLE, "1") };
    }
}
