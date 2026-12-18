#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// With `mimalloc`, the app runs mimalloc tuned to return freed memory at once
/// (`hub_desktop_lib::tune_mimalloc`); otherwise the platform allocator.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // Linux: the AppImage's WebKitGTK opens a blank window on NVIDIA Wayland without this.
    // SAFETY: this is the first startup action, before Tauri or any worker threads.
    #[cfg(target_os = "linux")]
    unsafe {
        hub_desktop_lib::disable_dmabuf_renderer()
    };
    // SAFETY: this is the first startup action, before Tauri or any worker threads.
    unsafe { hub_desktop_lib::clear_webview_runtime_overrides() };
    #[cfg(feature = "mimalloc")]
    hub_desktop_lib::tune_mimalloc();
    // Threads the app and its libraries spawn get 8 MiB of stack unless the caller chose a size
    // (see build.rs and `install_async_runtime`).
    if std::env::var_os("RUST_MIN_STACK").is_none() {
        // SAFETY: the process is still single-threaded; no thread exists yet that could read
        // the environment concurrently.
        unsafe { std::env::set_var("RUST_MIN_STACK", "8388608") };
    }
    // Yapps need an X11 window handle: a Wayland session starts on XWayland (before GTK).
    // SAFETY: still single-threaded, as above.
    #[cfg(target_os = "linux")]
    unsafe {
        hub_desktop_lib::prefer_x11_backend()
    };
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
