//! The host's say over the webview's screen capture (T13, SS3,
//! `docs/design/screen-share.md`, "Security"). The webview asks for capture
//! only when the user clicked "Go live" or "Change source": the page arms the
//! gate just before it calls `getDisplayMedia`, and disarms it once that call
//! settled. The platform hook -- WebView2's `ScreenCaptureStarting` event on
//! Windows, WebKitGTK's `permission-request` signal on Linux
//! (`screen_share_commands.rs`) -- lets a capture through only while the gate
//! is armed, and each arming lets one capture through. Anything else that asks
//! for the screen -- a frame of the page, a script -- is cancelled.
//!
//! macOS captures natively (`native.rs`), so its webview never captures.

use hub_core::sync::LockExt;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Whether this process installed the platform's capture hook. The hook is process-wide, so
/// every account's gate reports capture as available, not only the gate current at install.
static GUARD_INSTALLED: AtomicBool = AtomicBool::new(false);

/// How long an arming lasts if no capture starts: the page calls
/// `getDisplayMedia` right after it arms.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) const ARM_WINDOW: Duration = Duration::from_secs(10);

/// Whether a capture the webview starts is one the host asked for.
#[derive(Debug, Default)]
pub(crate) struct CaptureGate {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    armed_until: Mutex<Option<Instant>>,
    guard_ready: AtomicBool,
}

impl CaptureGate {
    /// Lets the next capture that starts before [`ARM_WINDOW`] has passed
    /// since `now` through.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) fn arm(&self, now: Instant) {
        *self.armed_until.lock_unpoisoned() = Some(now + ARM_WINDOW);
    }

    /// The page's `getDisplayMedia` settled: no capture is expected.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) fn disarm(&self) {
        *self.armed_until.lock_unpoisoned() = None;
    }

    /// Whether a capture that starts at `now` is one the host asked for. The
    /// arming is used up: a second capture needs a new one.
    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    pub(crate) fn take(&self, now: Instant) -> bool {
        self.armed_until
            .lock_unpoisoned()
            .take()
            .is_some_and(|until| now <= until)
    }

    /// The platform hook is installed: captures the gate does not allow are
    /// cancelled.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub(crate) fn guard_installed(&self) {
        self.guard_ready.store(true, Ordering::Release);
        GUARD_INSTALLED.store(true, Ordering::Release);
    }

    /// Whether `uri` is a page of the app itself -- the bundled origin, or the
    /// dev server on this machine -- the only pages a capture may be granted
    /// to. Whether the webview asks for the frame of a page cannot be told, so
    /// the page the user sees is the one checked.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn allows_page(uri: &str) -> bool {
        let Some((scheme, rest)) = uri.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        match (scheme, authority) {
            ("tauri", "localhost") | ("http" | "https", "tauri.localhost") => true,
            ("http", authority) => authority.strip_prefix("localhost:").is_some_and(|port| {
                !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
            }),
            _ => false,
        }
    }

    /// Whether the webview can capture the screen on this platform: its hook
    /// is installed, so no capture starts unguarded. The hook is process-wide,
    /// so a gate built for a later account answers yes as well.
    pub(crate) fn webview_capture(&self) -> bool {
        self.guard_ready.load(Ordering::Acquire) || GUARD_INSTALLED.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guard flag is process-wide; tests that read or set it take this lock and reset it.
    static GUARD_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn with_clean_guard(test: impl FnOnce()) {
        let _held = GUARD_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        GUARD_INSTALLED.store(false, Ordering::Release);
        test();
        GUARD_INSTALLED.store(false, Ordering::Release);
    }

    #[test]
    fn a_capture_nobody_armed_is_not_allowed() {
        let gate = CaptureGate::default();
        assert!(!gate.take(Instant::now()));
    }

    #[test]
    fn one_arming_lets_one_capture_through() {
        let gate = CaptureGate::default();
        let now = Instant::now();
        gate.arm(now);
        assert!(gate.take(now + Duration::from_secs(1)));
        assert!(!gate.take(now + Duration::from_secs(2)), "used up");
    }

    #[test]
    fn an_arming_lapses() {
        let gate = CaptureGate::default();
        let now = Instant::now();
        gate.arm(now);
        assert!(!gate.take(now + ARM_WINDOW + Duration::from_millis(1)));
        assert!(!gate.take(now), "a lapsed arming is gone, not kept");
    }

    #[test]
    fn disarming_takes_the_arming_back() {
        let gate = CaptureGate::default();
        let now = Instant::now();
        gate.arm(now);
        gate.disarm();
        assert!(!gate.take(now));
    }

    #[test]
    fn arming_again_starts_the_window_over() {
        let gate = CaptureGate::default();
        let now = Instant::now();
        gate.arm(now);
        gate.arm(now + Duration::from_secs(8));
        assert!(gate.take(now + Duration::from_secs(15)));
    }

    #[test]
    fn only_the_apps_own_pages_may_be_granted_a_capture() {
        for own in [
            "tauri://localhost",
            "tauri://localhost/",
            "tauri://localhost/index.html?x=1#y",
            "http://tauri.localhost/",
            "https://tauri.localhost/assets/app.js",
            "http://localhost:1420",
            "http://localhost:1420/",
            "http://localhost:5173/#/spaces",
        ] {
            assert!(CaptureGate::allows_page(own), "{own}");
        }
        for foreign in [
            "",
            "about:blank",
            "https://example.com/",
            "https://www.youtube-nocookie.com/embed/x",
            "http://localhost/",
            "http://localhost:/",
            "http://localhost:1420.evil.com/",
            "http://localhost.evil.com:1420/",
            "https://localhost:1420/",
            "tauri://localhost.evil.com/",
            "http://tauri.localhost.evil.com/",
            "tauri://evil/localhost",
        ] {
            assert!(!CaptureGate::allows_page(foreign), "{foreign}");
        }
    }

    #[test]
    fn the_webview_captures_only_once_its_hook_is_in() {
        with_clean_guard(|| {
            let gate = CaptureGate::default();
            assert!(!gate.webview_capture());
            gate.guard_ready.store(true, Ordering::Release);
            assert!(gate.webview_capture());
        });
    }

    /// Finding 3: the platform hook is installed once per process, so a gate built for the
    /// account that opens after a swap reports capture support too.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn a_later_accounts_gate_knows_the_process_hook_is_installed() {
        with_clean_guard(|| {
            let first = CaptureGate::default();
            let later = CaptureGate::default();
            first.guard_installed();
            assert!(later.webview_capture());
        });
    }
}
