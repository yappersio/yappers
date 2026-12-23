//! Windows product startup clears inherited `WEBVIEW2_*` environment overrides (debugging,
//! browser arguments, runtime folder). WebView2 policy-registry settings still apply, and other
//! platforms have no equivalent; see the threat model's local-compromise limit.
#[cfg(any(all(windows, not(feature = "runtime-e2e")), test))]
fn is_runtime_override(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy()
        .to_ascii_uppercase()
        .starts_with("WEBVIEW2_")
}

/// # Safety
/// Call only at process entry, before any threads or browser runtime exist.
pub unsafe fn clear_webview_runtime_overrides() {
    #[cfg(all(windows, not(feature = "runtime-e2e")))]
    {
        let keys: Vec<_> = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| is_runtime_override(key))
            .collect();
        for key in keys {
            // SAFETY: the caller guarantees single-threaded process startup.
            unsafe { std::env::remove_var(key) };
        }
    }
}

/// Linux: whether GTK should start on X11 (XWayland). Yapps run in wry's child WebKitGTK
/// view, which needs an X11 window handle, so on a Wayland session that also offers an X
/// display the whole app starts on XWayland unless the person chose a backend themselves
/// (decision 2026-12-04: the app handles this, not the person).
#[cfg(any(target_os = "linux", test))]
fn wants_x11_backend(backend_set: bool, display: bool, wayland: bool) -> bool {
    !backend_set && display && wayland
}

/// Sets `GDK_BACKEND=x11` where [`wants_x11_backend`] says so.
///
/// # Safety
/// Call only at process entry, before any threads or GTK exist.
#[cfg(target_os = "linux")]
pub unsafe fn prefer_x11_backend() {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if wants_x11_backend(set("GDK_BACKEND"), set("DISPLAY"), set("WAYLAND_DISPLAY")) {
        // SAFETY: the caller guarantees single-threaded process startup.
        unsafe { std::env::set_var("GDK_BACKEND", "x11") };
    }
}

/// Linux: whether WebKitGTK's DMA-BUF renderer must be turned off. On a Wayland session with an
/// NVIDIA driver it opens a blank window unless disabled; a variable the person set themselves
/// always wins. `env` is the process environment lookup.
#[cfg(any(target_os = "linux", test))]
fn should_disable_dmabuf(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    nvidia_present: bool,
) -> bool {
    let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    !set("WEBKIT_DISABLE_DMABUF_RENDERER") && set("WAYLAND_DISPLAY") && nvidia_present
}

/// Sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` where [`should_disable_dmabuf`] says so, so the
/// AppImage's WebKitGTK renders on NVIDIA Wayland (owner report, release 0.0.2).
///
/// # Safety
/// Call only at process entry, before any threads or GTK exist.
#[cfg(target_os = "linux")]
pub unsafe fn disable_dmabuf_renderer() {
    let nvidia = std::path::Path::new("/proc/driver/nvidia/version").exists();
    if should_disable_dmabuf(|name| std::env::var_os(name), nvidia) {
        // SAFETY: the caller guarantees single-threaded process startup.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(
        pairs: &'a [(&'a str, &'a str)],
    ) -> impl Fn(&str) -> Option<std::ffi::OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| std::ffi::OsString::from(value))
        }
    }

    #[test]
    fn a_wayland_nvidia_session_without_the_variable_turns_dmabuf_off() {
        assert!(should_disable_dmabuf(
            env(&[("WAYLAND_DISPLAY", "wayland-1")]),
            true
        ));
    }

    #[test]
    fn a_variable_the_person_set_always_wins() {
        assert!(!should_disable_dmabuf(
            env(&[
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("WEBKIT_DISABLE_DMABUF_RENDERER", "0"),
            ]),
            true
        ));
    }

    #[test]
    fn no_nvidia_driver_keeps_dmabuf_on() {
        assert!(!should_disable_dmabuf(
            env(&[("WAYLAND_DISPLAY", "wayland-1")]),
            false
        ));
    }

    #[test]
    fn an_x11_or_unset_wayland_session_keeps_dmabuf_on() {
        assert!(!should_disable_dmabuf(env(&[]), true));
        assert!(!should_disable_dmabuf(
            env(&[("WAYLAND_DISPLAY", "")]),
            true
        ));
    }

    #[test]
    fn a_wayland_session_with_an_x_display_starts_on_x11_unless_a_backend_was_chosen() {
        assert!(wants_x11_backend(false, true, true));
        assert!(
            !wants_x11_backend(true, true, true),
            "the person's own choice wins"
        );
        assert!(
            !wants_x11_backend(false, false, true),
            "no XWayland: nothing to switch to"
        );
        assert!(
            !wants_x11_backend(false, true, false),
            "an X11 session already is one"
        );
    }
    #[test]
    fn removes_debugging_and_all_runtime_overrides_case_insensitively() {
        for key in [
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
            "WEBVIEW2_USER_DATA_FOLDER",
            "WebView2_Release_Channel_Preference",
            "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
            "WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER",
            "WEBVIEW2_FUTURE_OVERRIDE",
        ] {
            assert!(is_runtime_override(std::ffi::OsStr::new(key)), "{key}");
        }
        for key in [
            "PATH",
            "HUB_DATA_DIR",
            "RUST_MIN_STACK",
            "NOT_WEBVIEW2_OVERRIDE",
        ] {
            assert!(!is_runtime_override(std::ffi::OsStr::new(key)), "{key}");
        }
    }
}
