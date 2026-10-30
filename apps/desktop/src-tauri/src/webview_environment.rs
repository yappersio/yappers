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

#[cfg(test)]
mod tests {
    use super::*;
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
