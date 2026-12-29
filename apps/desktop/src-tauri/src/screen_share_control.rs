//! Remote control's platform edge (`docs/design/remote-control.md`): the
//! injection backend, the Yappers-window resolver, the local-input clock, the
//! emergency hotkey and the screen-lock watch. The grant state machine and
//! every check between a batch and the operating system live in hub-app
//! (`screen_share/control.rs`); this module supplies the real OS pieces and
//! the two local stops that do not come from a peer.
//!
//! Windows uses `SendInput`: absolute points mapped to the monitor, Unicode
//! text as `KEYEVENTF_UNICODE`, special keys as virtual-key codes. The
//! foreground window's elevation is checked first: UIPI is never bypassed.
//! Local input is counted by low-level mouse and keyboard hooks on their own
//! message-loop thread; events flagged `LL*_INJECTED` (including the lower-IL
//! variants) never move the clock, so a batch's own `SendInput` events do not
//! pause the next batch. The same hooks swallow a tagged event whose target
//! root is Yappers or elevated, and count the non-injected key-downs of the
//! emergency hotkey.
//!
//! macOS posts `CGEvent`s and needs Accessibility permission;
//! `CGPreflightPostEventAccess` decides whether a grant may start. Until it
//! is given the control request says how to allow it. The idle clock reads
//! only `kCGEventSourceStateHIDSystemState`, never the combined session.
//!
//! Linux X11 uses XTest for injection and XInput2 raw events for real-device
//! input: XTest events do not produce raw events. If XI2 is missing, control
//! is refused rather than silently dropping local-input-wins. Wayland has no
//! accepted remote-desktop crate in this lock file: it refuses rather than
//! falling back to X11.
//!
//! The hotkey (Ctrl+Alt+Shift+S, or Shift three times quickly) and a locked
//! or switched desktop stop control through
//! [`crate::state::DesktopState::screen_share_stop_control`]. The watcher
//! sleeps while no control request waits and no controller is live; while one
//! is, it checks every 200 ms.

use std::sync::Arc;

use hub_app::{
    ControlAvailability, ControlEnd, ControlPlatform, IdleSource, InjectError, InjectEvent,
    InputInjector, MonitorRect, WindowJudge,
};

/// The centre of `monitor`, in its own absolute coordinates.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn monitor_centre(monitor: MonitorRect) -> (i32, i32) {
    (
        monitor
            .x
            .saturating_add(i32::try_from(monitor.width / 2).unwrap_or(i32::MAX / 2)),
        monitor
            .y
            .saturating_add(i32::try_from(monitor.height / 2).unwrap_or(i32::MAX / 2)),
    )
}

/// Installs this device's control backend on the account's screen share.
pub(crate) fn install(app: &Arc<hub_app::HubApp>) {
    let (injector, windows, idle) = platform::backend();
    app.screen_share()
        .set_control_backend(injector, windows, idle);
}

/// Starts the local control stops of this account: the emergency hotkey and
/// the OS screen lock. Ends with the account runtime.
pub(crate) fn spawn_watch(
    app: tauri::AppHandle,
    runtime: &Arc<crate::account_host::AccountRuntime>,
) {
    #[cfg(target_os = "windows")]
    register_webview2_browser_ids(&app);
    let state = Arc::clone(runtime.state());
    runtime.spawn("screen-share-control-watch", async move {
        let _ = app;
        platform::watch(state).await;
    });
}

/// Treat the WebView2 browser process as Yappers content: an unowned
/// dropdown or context menu belongs to it, not to a stranger.
#[cfg(target_os = "windows")]
fn register_webview2_browser_ids(app: &tauri::AppHandle) {
    use tauri::Manager;
    for label in ["main", "draw-overlay", "control-glow", "control-pill"] {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        let _ = window.with_webview(|webview| {
            // SAFETY: WebView2 COM calls on the controller Tauri hands over,
            // on the thread that owns it.
            unsafe {
                if let Ok(core) = webview.controller().CoreWebView2() {
                    let mut pid = 0_u32;
                    if core.BrowserProcessId(&mut pid).is_ok() {
                        platform::register_browser_pid(pid);
                    }
                }
            }
        });
    }
}

/// A local stop the watcher saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalStop {
    Hotkey,
    ScreenLocked,
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    HookLost,
}

/// The Windows virtual-key codes the emergency hotkey watches.
#[cfg(any(target_os = "windows", test))]
pub(crate) const HOTKEY_VK_SHIFT: u32 = 0x10;
#[cfg(any(target_os = "windows", test))]
pub(crate) const HOTKEY_VK_CONTROL: u32 = 0x11;
#[cfg(any(target_os = "windows", test))]
pub(crate) const HOTKEY_VK_ALT: u32 = 0x12;
#[cfg(any(target_os = "windows", test))]
pub(crate) const HOTKEY_VK_S: u32 = 0x53;
/// The low-level hook names the left and right keys themselves.
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_LSHIFT: u32 = 0xa0;
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_RSHIFT: u32 = 0xa1;
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_LCONTROL: u32 = 0xa2;
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_RCONTROL: u32 = 0xa3;
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_LALT: u32 = 0xa4;
#[cfg(any(target_os = "windows", test))]
const HOTKEY_VK_RALT: u32 = 0xa5;
/// Three Shift presses within this window stop control.
pub(crate) const HOTKEY_SHIFT_WINDOW_MS: u64 = 900;

/// Whether `vk` is either Shift key the low-level hook may report.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) const fn is_shift_key(vk: u32) -> bool {
    matches!(vk, HOTKEY_VK_SHIFT | HOTKEY_VK_LSHIFT | HOTKEY_VK_RSHIFT)
}

/// The held-key mask after one key transition, and whether this transition
/// completed Ctrl+Alt+Shift+S. Only a fresh S press fires, so key repeat does
/// not stop control again.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn hotkey_press(mask: u32, vk: u32, down: bool) -> (u32, bool) {
    let bit = match vk {
        HOTKEY_VK_SHIFT | HOTKEY_VK_LSHIFT | HOTKEY_VK_RSHIFT => 0b0001,
        HOTKEY_VK_CONTROL | HOTKEY_VK_LCONTROL | HOTKEY_VK_RCONTROL => 0b0010,
        HOTKEY_VK_ALT | HOTKEY_VK_LALT | HOTKEY_VK_RALT => 0b0100,
        HOTKEY_VK_S => 0b1000,
        _ => 0,
    };
    if bit == 0 {
        return (mask, false);
    }
    let was_down = mask & bit != 0;
    let next = if down { mask | bit } else { mask & !bit };
    let combo = next & 0b1111 == 0b1111;
    let fired = down && !was_down && vk == HOTKEY_VK_S && combo;
    (next, fired)
}

/// The third fresh Shift press within [`HOTKEY_SHIFT_WINDOW_MS`] fires and
/// starts a new streak; a slower press starts over.
#[must_use]
pub(crate) fn shift_streak(count: u8, last_ms: u64, now_ms: u64) -> (u8, u64, bool) {
    let count = if last_ms != 0 && now_ms.saturating_sub(last_ms) <= HOTKEY_SHIFT_WINDOW_MS {
        count.saturating_add(1)
    } else {
        1
    };
    if count >= 3 {
        (0, now_ms, true)
    } else {
        (count, now_ms, false)
    }
}

/// Whether a window, its root or the root's owner runs in this process or
/// the WebView2 browser process that hosts its content. WebView2's child
/// windows belong to msedgewebview2.exe, so the leaf alone is never enough;
/// an unowned WebView2 popup belongs to the browser process instead.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn root_belongs_to_app(
    leaf: Option<u32>,
    root: Option<u32>,
    root_owner: Option<u32>,
    ours: u32,
    browsers: &[u32],
) -> bool {
    [leaf, root, root_owner]
        .into_iter()
        .flatten()
        .any(|pid| pid == ours || browsers.contains(&pid))
}

/// A tagged event is swallowed when the target root is ours or elevated: the
/// queue cannot outrun the check `SendInput` already passed.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn swallow_tagged(tagged: bool, ours: bool, elevated: bool) -> bool {
    tagged && (ours || elevated)
}

/// Elevation, failing closed: a process whose token cannot be read is
/// treated as elevated.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn elevation_from_query(opened: bool, elevated: bool) -> bool {
    elevated || !opened
}

/// Yappers refuses to inject from an elevated process: the share never
/// granted the wider desktop.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) const fn windows_availability(elevated: bool) -> ControlAvailability {
    if elevated {
        ControlAvailability::Elevated
    } else {
        ControlAvailability::Ready
    }
}

/// A hook watchdog: real input at or after the hook's last event, by more
/// than about a second, means the hooks stopped receiving events while the
/// input stream went on.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn hook_stalled(last_event_ms: u64, last_input_ms: u64) -> bool {
    last_input_ms > last_event_ms.saturating_add(1_000)
}

/// A virtual-desktop coordinate as `SendInput`'s 0..=65535 absolute value.
/// A span of one pixel or less (a disconnected or switching session) maps to
/// 0 rather than dividing by zero.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn normalise_virtual_coord(value: i32, from: i32, span: i32) -> i32 {
    if span <= 1 {
        return 0;
    }
    let last = i64::from(span) - 1;
    let offset = (i64::from(value) - i64::from(from)).clamp(0, last);
    i32::try_from(offset * 65_535 / last).unwrap_or(0)
}

/// The last input's time in `GetTickCount64` millis, from `GetLastInputInfo`'s
/// 32-bit tick. The age is taken modulo 2^32, so the 49.7-day wrap of the
/// 32-bit tick never turns it into a huge age.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub(crate) fn last_input_ms(now: u64, last_input_tick: u32) -> u64 {
    let now32 = u32::try_from(now & 0xffff_ffff).unwrap_or(u32::MAX);
    now.saturating_sub(u64::from(now32.wrapping_sub(last_input_tick)))
}

/// The X11 keycode whose keysym list holds `keysym`, from a
/// `GetKeyboardMapping` reply. A reply with no keysyms per keycode maps
/// nothing instead of panicking.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub(crate) fn keycode_in_mapping(keysyms: &[u32], per: usize, min: u8, keysym: u32) -> Option<u8> {
    if per == 0 {
        return None;
    }
    keysyms
        .chunks(per)
        .position(|symbols| symbols.contains(&keysym))
        .and_then(|index| u8::try_from(usize::from(min) + index).ok())
}

/// The X11 button for a control button code: left 1, right 3, middle 2.
/// Any other code is not a button (and never a scroll).
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub(crate) const fn x11_button(code: u16) -> Option<u8> {
    match code {
        1 => Some(1),
        2 => Some(3),
        3 => Some(2),
        _ => None,
    }
}

/// The X11 scroll button and click count for a wheel delta; nothing for 0.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub(crate) fn x11_wheel(delta: i32) -> Option<(u8, u32)> {
    if delta == 0 {
        return None;
    }
    Some((if delta > 0 { 4 } else { 5 }, delta.unsigned_abs().min(10)))
}

/// The build flag that enables remote control on platforms the coordinator
/// has not verified on real hardware yet.
#[cfg_attr(target_os = "windows", allow(dead_code))]
#[must_use]
pub(crate) fn unverified_platform_allowed(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The macOS window numbers of Yappers's own glow and Stop pill.
#[cfg(any(target_os = "macos", test))]
static OVERLAY_WINDOWS: std::sync::Mutex<std::collections::BTreeSet<i64>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Record a glow/pill window number so the macOS point check skips exactly
/// those windows, not every floating window.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn register_overlay_window_number(number: i64) {
    if number != 0 {
        OVERLAY_WINDOWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(number);
    }
}

/// Forget a glow/pill window number when its window is destroyed.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn unregister_overlay_window_number(number: i64) {
    OVERLAY_WINDOWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&number);
}

/// Whether `number` is one of Yappers's registered glow/pill windows.
#[cfg(any(target_os = "macos", test))]
#[must_use]
pub(crate) fn is_overlay_window_number(number: i64) -> bool {
    OVERLAY_WINDOWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&number)
}

/// Yappers's own always-on-top X11 overlays are skipped by the point check.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub(crate) fn x11_overlay_window(owner_is_ours: bool, above: bool) -> bool {
    owner_is_ours && above
}

/// Whether a point is inside a window's half-open rectangle. The macOS and
/// X11 point checks share this decision.
#[cfg_attr(target_os = "windows", allow(dead_code))]
#[must_use]
pub(crate) fn point_in_bounds(
    x: f64,
    y: f64,
    left: f64,
    top: f64,
    width: f64,
    height: f64,
) -> bool {
    x >= left && y >= top && x < left + width && y < top + height
}

mod platform {
    use super::*;

    #[cfg(target_os = "windows")]
    pub(super) use windows::register_browser_pid;

    #[cfg(target_os = "windows")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        (
            Arc::new(windows::WindowsInjector),
            Arc::new(windows::WindowsWindows),
            Arc::new(windows::WindowsIdle),
        )
    }

    #[cfg(target_os = "macos")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        if !unverified_platform_allowed(option_env!("HUB_REMOTE_CONTROL_UNVERIFIED_PLATFORMS")) {
            return (
                Arc::new(Unsupported(ControlAvailability::Unverified)),
                Arc::new(NoWindows),
                Arc::new(NoIdle),
            );
        }
        (
            Arc::new(macos::MacInjector),
            Arc::new(macos::MacWindows),
            Arc::new(macos::MacIdle),
        )
    }

    /// Whether this is a Wayland session: the one test the startup gate and the X11 focus judge
    /// share (review of land/c2), so neither trusts X11 where the other would not.
    #[cfg(target_os = "linux")]
    pub(super) fn wayland_session() -> bool {
        std::env::var("WAYLAND_DISPLAY").is_ok()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland")
    }

    #[cfg(target_os = "linux")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        if wayland_session() {
            return (
                Arc::new(Unsupported(ControlAvailability::Wayland)),
                Arc::new(NoWindows),
                Arc::new(NoIdle),
            );
        }
        if !unverified_platform_allowed(option_env!("HUB_REMOTE_CONTROL_UNVERIFIED_PLATFORMS")) {
            return (
                Arc::new(Unsupported(ControlAvailability::Unverified)),
                Arc::new(NoWindows),
                Arc::new(NoIdle),
            );
        }
        let raw = Arc::new(linux::X11Raw::default());
        (
            Arc::new(linux::X11Injector::new(Arc::clone(&raw))),
            Arc::new(linux::X11Windows::default()),
            Arc::new(linux::X11Idle::new(raw)),
        )
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        (
            Arc::new(Unsupported(ControlAvailability::Unsupported)),
            Arc::new(NoWindows),
            Arc::new(NoIdle),
        )
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(super) async fn wait_for_control_session(
        watch: &mut tokio::sync::watch::Receiver<bool>,
    ) -> bool {
        loop {
            if *watch.borrow_and_update() {
                return true;
            }
            if watch.changed().await.is_err() {
                return false;
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) async fn watch(state: Arc<crate::state::DesktopState>) {
        let mut control = state.app().screen_share().watch_control_session();
        loop {
            if !wait_for_control_session(&mut control).await {
                return;
            }
            // Drop stops seen before this session, then read the lock before control can start.
            let _ = windows::take_hotkey();
            let mut locked = windows::screen_locked();
            if locked {
                let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                locked = false;
            }
            loop {
                if !*control.borrow_and_update() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                // The keyboard hook itself saw the triple Shift or the combo;
                // no GetAsyncKeyState polling exists any more.
                if windows::take_hotkey() {
                    let _ = stop_control(&state, LocalStop::Hotkey).await;
                    continue;
                }
                if windows::hooks_stalled() {
                    let _ = stop_control(&state, LocalStop::HookLost).await;
                    continue;
                }
                let screen_locked = windows::screen_locked();
                if screen_locked && !locked {
                    let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                }
                locked = screen_locked;
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) async fn watch(state: Arc<crate::state::DesktopState>) {
        let mut control = state.app().screen_share().watch_control_session();
        loop {
            if !wait_for_control_session(&mut control).await {
                return;
            }
            // Drop stops seen before this session, then read the lock before control can start.
            let _ = macos::take_failure();
            let _ = macos::take_stop();
            let mut locked = macos::screen_locked();
            if locked {
                let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                locked = false;
            }
            loop {
                if !*control.borrow_and_update() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if macos::take_failure() {
                    let _ = stop_control(&state, LocalStop::HookLost).await;
                    continue;
                }
                if macos::take_stop() {
                    let _ = stop_control(&state, LocalStop::Hotkey).await;
                    continue;
                }
                let screen_locked = macos::screen_locked();
                if screen_locked && !locked {
                    let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                }
                locked = screen_locked;
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn watch(state: Arc<crate::state::DesktopState>) {
        let mut control = state.app().screen_share().watch_control_session();
        loop {
            if !wait_for_control_session(&mut control).await {
                return;
            }
            // Drop stops seen before this session, then read the lock before control can start.
            let _ = linux::take_hotkey();
            let mut locked = linux::screen_locked();
            if locked {
                let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                locked = false;
            }
            loop {
                if !*control.borrow_and_update() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if linux::take_hotkey() {
                    let _ = stop_control(&state, LocalStop::Hotkey).await;
                    continue;
                }
                let screen_locked = linux::screen_locked();
                if screen_locked && !locked {
                    let _ = stop_control(&state, LocalStop::ScreenLocked).await;
                }
                locked = screen_locked;
            }
        }
    }

    async fn stop_control(state: &crate::state::DesktopState, stop: LocalStop) -> bool {
        state
            .screen_share_stop_control(reason_of(stop))
            .await
            .is_ok()
    }

    /// The closed reason a local stop writes in the log and tells the page.
    pub(super) const fn reason_of(stop: LocalStop) -> ControlEnd {
        match stop {
            LocalStop::Hotkey => ControlEnd::Hotkey,
            LocalStop::ScreenLocked => ControlEnd::ScreenLocked,
            #[cfg(any(target_os = "windows", target_os = "macos", test))]
            LocalStop::HookLost => ControlEnd::HookLost,
        }
    }

    /// A backend that refuses: a platform without injection.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    struct Unsupported(ControlAvailability);

    impl InputInjector for Unsupported {
        fn availability(&self) -> ControlAvailability {
            self.0
        }

        fn platform(&self) -> ControlPlatform {
            ControlPlatform::Other
        }

        fn inject(&self, _event: &InjectEvent) -> Result<(), InjectError> {
            Err(InjectError::Unavailable)
        }
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub(super) struct NoWindows;

    impl WindowJudge for NoWindows {
        fn app_window_at(&self, _x: i32, _y: i32) -> bool {
            false
        }

        fn foreground_is_app(&self) -> bool {
            false
        }
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub(super) struct NoIdle;

    impl IdleSource for NoIdle {
        fn since_local_input(&self) -> Option<std::time::Duration> {
            None
        }
    }

    #[cfg(target_os = "windows")]
    mod windows {
        use std::{
            sync::{
                Mutex, MutexGuard, PoisonError,
                atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
                mpsc,
            },
            thread,
            time::Duration,
        };

        use hub_core::video_media::{ControlEvent, ControlKey};
        use windows::Win32::{
            Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
            Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint, MonitorFromWindow},
            Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
            System::{
                StationsAndDesktops::{CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop},
                SystemInformation::GetTickCount64,
                Threading::{
                    GetCurrentThread, GetCurrentThreadId, OpenProcess, OpenProcessToken,
                    PROCESS_QUERY_LIMITED_INFORMATION, SetThreadPriority,
                    THREAD_PRIORITY_TIME_CRITICAL,
                },
            },
            UI::{
                Input::KeyboardAndMouse::{
                    GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
                    KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
                    LASTINPUTINFO, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
                    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
                    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
                    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
                    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME,
                    VK_L, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_Q, VK_R, VK_RETURN,
                    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_X,
                },
                WindowsAndMessaging::{
                    CallNextHookEx, DispatchMessageW, GA_ROOT, GA_ROOTOWNER, GetAncestor,
                    GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW,
                    GetSystemMetrics, GetWindowThreadProcessId, KBDLLHOOKSTRUCT,
                    KBDLLHOOKSTRUCT_FLAGS, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, LLMHF_INJECTED,
                    LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
                    PostThreadMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                    SM_YVIRTUALSCREEN, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
                    WindowFromPoint,
                },
            },
        };

        use super::super::{
            ControlAvailability, ControlPlatform, IdleSource, InjectError, InjectEvent,
            InputInjector, MonitorRect, WindowJudge, elevation_from_query, hotkey_press,
            monitor_centre, root_belongs_to_app, shift_streak, swallow_tagged,
            windows_availability,
        };

        pub(super) struct WindowsInjector;

        impl InputInjector for WindowsInjector {
            fn availability(&self) -> ControlAvailability {
                windows_availability(is_elevated(std::process::id()))
            }

            fn platform(&self) -> ControlPlatform {
                ControlPlatform::Windows
            }

            fn inject(&self, event: &InjectEvent) -> Result<(), InjectError> {
                let pointer = matches!(
                    event.event.kind,
                    ControlEvent::MOVE
                        | ControlEvent::BUTTON_DOWN
                        | ControlEvent::BUTTON_UP
                        | ControlEvent::WHEEL
                );
                let foreground = unsafe { GetForegroundWindow() };
                let foreground_elevated = cache_window(foreground).unwrap_or(false);
                let point_elevated = pointer
                    && cache_window(unsafe {
                        WindowFromPoint(POINT {
                            x: event.x,
                            y: event.y,
                        })
                    })
                    .unwrap_or(false);
                if foreground_elevated || point_elevated {
                    return Err(InjectError::Elevated);
                }
                let control = &event.event;
                let sent = match control.kind {
                    ControlEvent::MOVE => mouse(event.x, event.y, MOUSEEVENTF_MOVE, 0),
                    ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP => {
                        let down = control.kind == ControlEvent::BUTTON_DOWN;
                        let flag = match control.code {
                            1 => {
                                if down {
                                    MOUSEEVENTF_LEFTDOWN
                                } else {
                                    MOUSEEVENTF_LEFTUP
                                }
                            }
                            2 => {
                                if down {
                                    MOUSEEVENTF_RIGHTDOWN
                                } else {
                                    MOUSEEVENTF_RIGHTUP
                                }
                            }
                            3 => {
                                if down {
                                    MOUSEEVENTF_MIDDLEDOWN
                                } else {
                                    MOUSEEVENTF_MIDDLEUP
                                }
                            }
                            _ => return Ok(()),
                        };
                        mouse(event.x, event.y, MOUSEEVENTF_MOVE | flag, 0)
                    }
                    ControlEvent::WHEEL => {
                        // A wheel tick is not a point: keep the pointer where
                        // it is and check the window at its last position.
                        let delta = control.x.clamp(-10, 10) * 120;
                        mouse(
                            0,
                            0,
                            MOUSEEVENTF_WHEEL,
                            u32::from_ne_bytes(i32::to_ne_bytes(delta)),
                        )
                    }
                    ControlEvent::KEY_DOWN | ControlEvent::KEY_UP => {
                        let Some(key) = virtual_key(ControlKey(control.code)) else {
                            return Ok(());
                        };
                        let up = control.kind == ControlEvent::KEY_UP;
                        key_input(
                            key,
                            0,
                            if up {
                                KEYEVENTF_KEYUP
                            } else {
                                KEYBD_EVENT_FLAGS(0)
                            },
                        )
                    }
                    ControlEvent::TEXT => {
                        let mut sent = 0_u32;
                        for unit in control.text.as_str().encode_utf16() {
                            sent += key_input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE);
                            sent += key_input(
                                VIRTUAL_KEY(0),
                                unit,
                                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            );
                        }
                        sent
                    }
                    // A kind this build does not know is ignored.
                    _ => 0,
                };
                if sent == 0 {
                    return Err(if foreground_is_elevated() {
                        InjectError::Elevated
                    } else {
                        InjectError::Failed
                    });
                }
                Ok(())
            }

            fn release(&self, event: &InjectEvent) -> Result<(), InjectError> {
                // Ups are harmless: no elevation precheck, and no tagged
                // swallow, so a stop path works while an admin window is in
                // front and never leaves a key down.
                let control = &event.event;
                let sent = match control.kind {
                    ControlEvent::BUTTON_UP => {
                        let flag = match control.code {
                            1 => MOUSEEVENTF_LEFTUP,
                            2 => MOUSEEVENTF_RIGHTUP,
                            3 => MOUSEEVENTF_MIDDLEUP,
                            _ => return Ok(()),
                        };
                        // Move to the safe point first, then release: a drag
                        // must not drop where the pointer happens to be.
                        let moved =
                            mouse_tagged(event.x, event.y, MOUSEEVENTF_MOVE, 0, RELEASE_TAG);
                        if moved == 0 {
                            return Err(InjectError::Failed);
                        }
                        mouse_tagged(0, 0, flag, 0, RELEASE_TAG)
                    }
                    // Only the Escape fallback may send a down here: it
                    // cancels a drag before the safe release.
                    ControlEvent::KEY_DOWN if release_down_allowed(control.code) => {
                        key_input_tagged(VK_ESCAPE, 0, KEYBD_EVENT_FLAGS(0), RELEASE_TAG)
                    }
                    ControlEvent::KEY_UP => {
                        let Some(key) = virtual_key(ControlKey(control.code)) else {
                            return Ok(());
                        };
                        key_input_tagged(key, 0, KEYEVENTF_KEYUP, RELEASE_TAG)
                    }
                    _ => return Ok(()),
                };
                if sent == 0 {
                    return Err(InjectError::Failed);
                }
                Ok(())
            }
        }

        /// Tags every event this build injects, so its own hooks can tell it
        /// from real input. Releases carry their own tag: they are injected
        /// too, but must never be swallowed.
        const INJECT_TAG: usize = 0x0059_4150_5045_5253;
        const RELEASE_TAG: usize = 0x0059_4150_5045_5254;

        /// A release path may send only the Escape key-down fallback; every
        /// other down stays refused.
        fn release_down_allowed(code: u16) -> bool {
            code == ControlKey::ESCAPE.0
        }

        fn mouse(x: i32, y: i32, flags: MOUSE_EVENT_FLAGS, data: u32) -> u32 {
            mouse_tagged(x, y, flags, data, INJECT_TAG)
        }

        fn mouse_tagged(x: i32, y: i32, flags: MOUSE_EVENT_FLAGS, data: u32, tag: usize) -> u32 {
            let (left, top) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                )
            };
            let (width, height) = unsafe {
                (
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                )
            };
            let normalised = super::super::normalise_virtual_coord;
            // A button up or a wheel keeps the pointer where it is; only a
            // move names an absolute virtual-desktop point.
            let flags = if flags.0 & MOUSEEVENTF_MOVE.0 != 0 {
                flags | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK
            } else {
                flags
            };
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: normalised(x, left, width),
                        dy: normalised(y, top, height),
                        mouseData: data,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: tag,
                    },
                },
            };
            unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) }
        }

        fn key_input(key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> u32 {
            key_input_tagged(key, scan, flags, INJECT_TAG)
        }

        fn key_input_tagged(
            key: VIRTUAL_KEY,
            scan: u16,
            flags: KEYBD_EVENT_FLAGS,
            tag: usize,
        ) -> u32 {
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: tag,
                    },
                },
            };
            unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) }
        }

        fn virtual_key(key: ControlKey) -> Option<VIRTUAL_KEY> {
            Some(match key {
                ControlKey::ENTER => VK_RETURN,
                ControlKey::BACKSPACE => VK_BACK,
                ControlKey::TAB => VK_TAB,
                ControlKey::ESCAPE => VK_ESCAPE,
                ControlKey::ARROW_LEFT => VK_LEFT,
                ControlKey::ARROW_RIGHT => VK_RIGHT,
                ControlKey::ARROW_UP => VK_UP,
                ControlKey::ARROW_DOWN => VK_DOWN,
                ControlKey::F1 => VK_F1,
                ControlKey::F2 => VIRTUAL_KEY(VK_F1.0 + 1),
                ControlKey::F3 => VIRTUAL_KEY(VK_F1.0 + 2),
                ControlKey::F4 => VIRTUAL_KEY(VK_F1.0 + 3),
                ControlKey::F5 => VIRTUAL_KEY(VK_F1.0 + 4),
                ControlKey::F6 => VIRTUAL_KEY(VK_F1.0 + 5),
                ControlKey::F7 => VIRTUAL_KEY(VK_F1.0 + 6),
                ControlKey::F8 => VIRTUAL_KEY(VK_F1.0 + 7),
                ControlKey::F9 => VIRTUAL_KEY(VK_F1.0 + 8),
                ControlKey::F10 => VIRTUAL_KEY(VK_F1.0 + 9),
                ControlKey::F11 => VIRTUAL_KEY(VK_F1.0 + 10),
                ControlKey::F12 => VIRTUAL_KEY(VK_F1.0 + 11),
                ControlKey::CONTROL => VK_CONTROL,
                ControlKey::ALT => VK_MENU,
                ControlKey::SHIFT => VK_SHIFT,
                ControlKey::META => VK_LWIN,
                ControlKey::DELETE => VK_DELETE,
                ControlKey::HOME => VK_HOME,
                ControlKey::END => VK_END,
                ControlKey::PAGE_UP => VK_PRIOR,
                ControlKey::PAGE_DOWN => VK_NEXT,
                ControlKey::SPACE => VK_SPACE,
                ControlKey::Q => VK_Q,
                ControlKey::R => VK_R,
                ControlKey::X => VK_X,
                ControlKey::L => VK_L,
                ControlKey::A => VIRTUAL_KEY(0x41),
                ControlKey::B => VIRTUAL_KEY(0x42),
                ControlKey::C => VIRTUAL_KEY(0x43),
                ControlKey::D => VIRTUAL_KEY(0x44),
                ControlKey::E => VIRTUAL_KEY(0x45),
                ControlKey::F => VIRTUAL_KEY(0x46),
                ControlKey::G => VIRTUAL_KEY(0x47),
                ControlKey::H => VIRTUAL_KEY(0x48),
                ControlKey::I => VIRTUAL_KEY(0x49),
                ControlKey::J => VIRTUAL_KEY(0x4a),
                ControlKey::K => VIRTUAL_KEY(0x4b),
                ControlKey::M => VIRTUAL_KEY(0x4d),
                ControlKey::N => VIRTUAL_KEY(0x4e),
                ControlKey::O => VIRTUAL_KEY(0x4f),
                ControlKey::P => VIRTUAL_KEY(0x50),
                ControlKey::S => VIRTUAL_KEY(0x53),
                ControlKey::T => VIRTUAL_KEY(0x54),
                ControlKey::U => VIRTUAL_KEY(0x55),
                ControlKey::V => VIRTUAL_KEY(0x56),
                ControlKey::W => VIRTUAL_KEY(0x57),
                ControlKey::Y => VIRTUAL_KEY(0x59),
                ControlKey::Z => VIRTUAL_KEY(0x5a),
                _ => return None,
            })
        }

        fn process_id(hwnd: HWND) -> Option<u32> {
            if hwnd.is_invalid() {
                return None;
            }
            let mut pid = 0_u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            (pid != 0).then_some(pid)
        }

        fn root_of(hwnd: HWND) -> HWND {
            unsafe { GetAncestor(hwnd, GA_ROOT) }
        }

        fn root_owner_of(hwnd: HWND) -> HWND {
            unsafe { GetAncestor(hwnd, GA_ROOTOWNER) }
        }

        /// Whether `hwnd`, its root or the root's owner belongs to Yappers.
        /// WebView2's content is msedgewebview2.exe's process, so the leaf
        /// pid alone would let a controller act on the app.
        static BROWSER_PIDS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

        /// Record a WebView2 browser process id as Yappers's content, so an
        /// unowned WebView2 popup (a select or context menu) reads as ours.
        pub(crate) fn register_browser_pid(pid: u32) {
            if pid == 0 {
                return;
            }
            for slot in &BROWSER_PIDS {
                if slot.load(Ordering::Acquire) == pid {
                    return;
                }
            }
            for slot in &BROWSER_PIDS {
                if slot
                    .compare_exchange(0, pid, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    return;
                }
            }
        }

        fn browser_pids() -> [u32; 8] {
            let mut pids = [0_u32; 8];
            for (slot, pid) in BROWSER_PIDS.iter().zip(pids.iter_mut()) {
                *pid = slot.load(Ordering::Acquire);
            }
            pids
        }

        fn window_is_ours(hwnd: HWND) -> bool {
            root_belongs_to_app(
                process_id(hwnd),
                process_id(root_of(hwnd)),
                process_id(root_owner_of(hwnd)),
                std::process::id(),
                &browser_pids(),
            )
        }

        fn target_pid(hwnd: HWND) -> Option<u32> {
            process_id(root_of(hwnd)).or_else(|| process_id(hwnd))
        }

        /// A pid-to-elevation snapshot, refreshed off the hook thread. The
        /// hook never opens a process or token.
        const CACHE_SLOTS: usize = 64;
        static CACHED_PIDS: [AtomicU32; CACHE_SLOTS] = [const { AtomicU32::new(0) }; CACHE_SLOTS];
        static CACHED_ELEVATED: [AtomicBool; CACHE_SLOTS] =
            [const { AtomicBool::new(false) }; CACHE_SLOTS];
        static CACHE_NEXT: AtomicU32 = AtomicU32::new(0);

        fn cache_pid(pid: u32, elevated: bool) {
            for index in 0..CACHE_SLOTS {
                if CACHED_PIDS[index].load(Ordering::Acquire) == pid {
                    CACHED_ELEVATED[index].store(elevated, Ordering::Release);
                    return;
                }
            }
            let index = usize::try_from(CACHE_NEXT.fetch_add(1, Ordering::AcqRel)).unwrap_or(0)
                % CACHE_SLOTS;
            CACHED_PIDS[index].store(pid, Ordering::Release);
            CACHED_ELEVATED[index].store(elevated, Ordering::Release);
        }

        fn cache_window(hwnd: HWND) -> Option<bool> {
            let pid = target_pid(hwnd)?;
            let elevated = is_elevated(pid);
            cache_pid(pid, elevated);
            Some(elevated)
        }

        fn clear_window_cache() {
            for index in 0..CACHE_SLOTS {
                CACHED_PIDS[index].store(0, Ordering::Release);
                CACHED_ELEVATED[index].store(false, Ordering::Release);
            }
        }

        fn refresh_window_cache() {
            let _ = cache_window(unsafe { GetForegroundWindow() });
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let _ = cache_window(unsafe { WindowFromPoint(point) });
            }
        }

        fn cached_elevated(pid: u32) -> bool {
            for index in 0..CACHE_SLOTS {
                if CACHED_PIDS[index].load(Ordering::Acquire) == pid {
                    return CACHED_ELEVATED[index].load(Ordering::Acquire);
                }
            }
            // An unknown window is treated as elevated: fail closed.
            true
        }

        fn is_elevated(pid: u32) -> bool {
            let opened = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
            let Ok(process) = opened else {
                // A process this one may not open is treated as elevated.
                return elevation_from_query(false, false);
            };
            let mut token = HANDLE::default();
            let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() };
            let _ = unsafe { CloseHandle(process) };
            if !opened {
                // A token this process may not read is a protected one.
                return elevation_from_query(false, false);
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut length = 0_u32;
            let read = unsafe {
                GetTokenInformation(
                    token,
                    TokenElevation,
                    Some(&mut elevation as *mut _ as *mut _),
                    std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                    &mut length,
                )
            }
            .is_ok();
            let _ = unsafe { CloseHandle(token) };
            elevation_from_query(read, read && elevation.TokenIsElevated != 0)
        }

        fn foreground_is_elevated() -> bool {
            let hwnd = unsafe { GetForegroundWindow() };
            target_pid(hwnd).is_some_and(is_elevated)
        }

        fn window_is_elevated(hwnd: HWND) -> bool {
            target_pid(hwnd).is_some_and(cached_elevated)
        }

        pub(super) struct WindowsWindows;

        impl WindowJudge for WindowsWindows {
            fn app_window_at(&self, x: i32, y: i32) -> bool {
                window_is_ours(unsafe { WindowFromPoint(POINT { x, y }) })
            }

            fn foreground_is_app(&self) -> bool {
                window_is_ours(unsafe { GetForegroundWindow() })
            }

            /// Hostile audit of land/c2: the focused window's monitor is the
            /// shared one. A window or monitor this process cannot place is
            /// refused.
            fn foreground_on_monitor(&self, monitor: MonitorRect) -> bool {
                let foreground = unsafe { GetForegroundWindow() };
                if foreground.is_invalid() {
                    return false;
                }
                let (x, y) = monitor_centre(monitor);
                let shared = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
                let focused = unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) };
                !shared.is_invalid() && shared == focused
            }

            /// Hostile audit of land/c2: the taskbar, its overflow and the
            /// top-level shell surfaces (Start, search, Action Center), by
            /// their root window's class.
            fn shell_window_at(&self, x: i32, y: i32) -> bool {
                let root = root_of(unsafe { WindowFromPoint(POINT { x, y }) });
                let mut class = [0_u16; 64];
                let length = unsafe { GetClassNameW(root, &mut class) };
                let class =
                    String::from_utf16_lossy(&class[..usize::try_from(length).unwrap_or(0)]);
                matches!(
                    class.as_str(),
                    "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "NotifyIconOverflowWindow"
                        | "TopLevelWindowForOverflowXamlIsland"
                        | "Windows.UI.Core.CoreWindow"
                )
            }
        }

        /// The hotkey the keyboard hook saw: SetEvent-free, a flag the
        /// watcher reads at its next tick.
        static HOTKEY_FIRED: AtomicBool = AtomicBool::new(false);
        static HOTKEY_MASK: AtomicU32 = AtomicU32::new(0);
        static SHIFT_COUNT: AtomicU8 = AtomicU8::new(0);
        static SHIFT_LAST_MS: AtomicU64 = AtomicU64::new(0);

        pub(super) fn take_hotkey() -> bool {
            HOTKEY_FIRED.swap(false, Ordering::AcqRel)
        }

        fn note_key(vk: u32, down: bool, now_ms: u64) {
            let mask = HOTKEY_MASK.load(Ordering::Acquire);
            let was_shift = mask & 0b0001 != 0;
            let (mask, combo) = hotkey_press(mask, vk, down);
            HOTKEY_MASK.store(mask, Ordering::Release);
            if combo {
                HOTKEY_FIRED.store(true, Ordering::Release);
            }
            if down && super::super::is_shift_key(vk) && !was_shift {
                let (count, last, fired) = shift_streak(
                    SHIFT_COUNT.load(Ordering::Acquire),
                    SHIFT_LAST_MS.load(Ordering::Acquire),
                    now_ms,
                );
                SHIFT_COUNT.store(count, Ordering::Release);
                SHIFT_LAST_MS.store(last, Ordering::Release);
                if fired {
                    HOTKEY_FIRED.store(true, Ordering::Release);
                }
            }
        }

        fn reset_hotkey() {
            HOTKEY_FIRED.store(false, Ordering::Release);
            HOTKEY_MASK.store(0, Ordering::Release);
            SHIFT_COUNT.store(0, Ordering::Release);
            SHIFT_LAST_MS.store(0, Ordering::Release);
        }

        /// The last input a real device made, in `GetTickCount64` millis. The
        /// low-level hooks write it; injected events never do.
        static HOOK_LAST_REAL_MS: AtomicU64 = AtomicU64::new(0);
        /// The last event either hook saw, injected included, for the
        /// watchdog.
        static HOOK_LAST_EVENT_MS: AtomicU64 = AtomicU64::new(0);
        static HOOKS_ACTIVE: AtomicBool = AtomicBool::new(false);
        static LOCAL_INPUT: std::sync::OnceLock<tokio::sync::watch::Sender<u64>> =
            std::sync::OnceLock::new();

        fn local_input_sender() -> &'static tokio::sync::watch::Sender<u64> {
            LOCAL_INPUT.get_or_init(|| tokio::sync::watch::channel(0).0)
        }

        fn notify_local_input() {
            local_input_sender().send_modify(|tick| *tick = tick.wrapping_add(1));
        }

        /// The watcher's fail-closed check: real input moved after the hooks'
        /// last stamp by more than a second, so the hooks are gone.
        pub(super) fn hooks_stalled() -> bool {
            if !HOOKS_ACTIVE.load(Ordering::Acquire) {
                return false;
            }
            let last = HOOK_LAST_EVENT_MS.load(Ordering::Acquire);
            if last == 0 {
                return false;
            }
            let mut info = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
                return false;
            }
            let now = unsafe { GetTickCount64() };
            let last_input = super::super::last_input_ms(now, info.dwTime);
            super::super::hook_stalled(last, last_input)
        }

        /// A keyboard hook's `flags` is injected, at either integrity.
        #[must_use]
        pub(super) fn keyboard_injected(flags: KBDLLHOOKSTRUCT_FLAGS) -> bool {
            flags.0 & (LLKHF_INJECTED.0 | LLKHF_LOWER_IL_INJECTED.0) != 0
        }

        /// A mouse hook's `flags` is injected, at either integrity.
        #[must_use]
        pub(super) fn mouse_injected(flags: u32) -> bool {
            flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0
        }

        unsafe extern "system" fn keyboard_hook(
            code: i32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if code >= 0 {
                HOOK_LAST_EVENT_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
                // SAFETY: a low-level keyboard hook always passes a
                // KBDLLHOOKSTRUCT for a non-negative code.
                let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
                if keyboard_injected(info.flags) {
                    // A tagged event over Yappers or an elevated window is
                    // dropped here, where the real target is known.
                    if info.dwExtraInfo == INJECT_TAG {
                        let target = unsafe { GetForegroundWindow() };
                        if swallow_tagged(true, window_is_ours(target), window_is_elevated(target))
                        {
                            return LRESULT(1);
                        }
                    }
                } else {
                    let now = unsafe { GetTickCount64() };
                    HOOK_LAST_REAL_MS.store(now, Ordering::Relaxed);
                    notify_local_input();
                    let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                    note_key(info.vkCode, down, now);
                }
            }
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }

        unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if code >= 0 {
                HOOK_LAST_EVENT_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
                // SAFETY: a low-level mouse hook always passes an
                // MSLLHOOKSTRUCT for a non-negative code.
                let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                if mouse_injected(info.flags) {
                    if info.dwExtraInfo == INJECT_TAG {
                        let target = unsafe { WindowFromPoint(info.pt) };
                        if swallow_tagged(true, window_is_ours(target), window_is_elevated(target))
                        {
                            return LRESULT(1);
                        }
                    }
                } else {
                    HOOK_LAST_REAL_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
                    notify_local_input();
                }
            }
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }

        fn seed_last_real() {
            let mut info = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            if unsafe { GetLastInputInfo(&mut info) }.as_bool() {
                let now = unsafe { GetTickCount64() };
                HOOK_LAST_REAL_MS.store(
                    super::super::last_input_ms(now, info.dwTime),
                    Ordering::Relaxed,
                );
            }
        }

        struct HookThread {
            thread_id: u32,
            join: thread::JoinHandle<()>,
            cache_stop: std::sync::Arc<AtomicBool>,
            cache_join: thread::JoinHandle<()>,
        }

        #[derive(Default)]
        struct HookState {
            users: usize,
            hook: Option<HookThread>,
        }

        /// One hook set for the whole desktop, reference-counted across
        /// accounts: one account's share ending never stops another's clock.
        static HOOKS: Mutex<HookState> = Mutex::new(HookState {
            users: 0,
            hook: None,
        });

        /// The Windows hardware-input clock: low-level mouse and keyboard hooks
        /// on their own message-loop thread, installed while any grant is
        /// live. Injected events (`LL*_INJECTED`) never move the clock.
        pub(super) struct WindowsIdle;

        impl Default for WindowsIdle {
            fn default() -> Self {
                Self
            }
        }

        impl WindowsIdle {
            fn start() -> bool {
                let mut state = lock(&HOOKS);
                if state.users > 0 {
                    state.users += 1;
                    return true;
                }
                clear_window_cache();
                let (ready, installed) = mpsc::sync_channel(1);
                let join = match thread::Builder::new()
                    .name("screen-share-hardware-input".to_owned())
                    .spawn(move || run_hooks(ready))
                {
                    Ok(join) => join,
                    Err(_) => return false,
                };
                let thread_id = match installed.recv() {
                    Ok(Ok(thread_id)) => thread_id,
                    _ => {
                        HOOKS_ACTIVE.store(false, Ordering::Release);
                        let _ = join.join();
                        return false;
                    }
                };
                let cache_stop = std::sync::Arc::new(AtomicBool::new(false));
                let stop = std::sync::Arc::clone(&cache_stop);
                let cache_join = match thread::Builder::new()
                    .name("screen-share-window-cache".to_owned())
                    .spawn(move || run_window_cache(stop))
                {
                    Ok(join) => join,
                    Err(_) => {
                        let _ =
                            unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
                        let _ = join.join();
                        HOOKS_ACTIVE.store(false, Ordering::Release);
                        return false;
                    }
                };
                HOOKS_ACTIVE.store(true, Ordering::Release);
                state.users = 1;
                state.hook = Some(HookThread {
                    thread_id,
                    join,
                    cache_stop,
                    cache_join,
                });
                true
            }

            fn stop() {
                let mut state = lock(&HOOKS);
                if state.users == 0 {
                    return;
                }
                state.users -= 1;
                if state.users > 0 {
                    return;
                }
                let hook = state.hook.take();
                HOOKS_ACTIVE.store(false, Ordering::Release);
                if let Some(hook) = hook {
                    let _ = unsafe {
                        PostThreadMessageW(hook.thread_id, WM_QUIT, WPARAM(0), LPARAM(0))
                    };
                    let _ = hook.join.join();
                    hook.cache_stop.store(true, Ordering::Release);
                    let _ = hook.cache_join.join();
                }
                HOOK_LAST_REAL_MS.store(0, Ordering::Release);
                HOOK_LAST_EVENT_MS.store(0, Ordering::Release);
                reset_hotkey();
            }
        }

        fn run_window_cache(stop: std::sync::Arc<AtomicBool>) {
            while !stop.load(Ordering::Acquire) {
                refresh_window_cache();
                thread::sleep(Duration::from_millis(50));
            }
        }

        fn run_hooks(ready: mpsc::SyncSender<Result<u32, ()>>) {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
            let mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0) };
            let keyboard =
                unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0) };
            let (mouse, keyboard) = match (mouse, keyboard) {
                (Ok(mouse), Ok(keyboard)) => (mouse, keyboard),
                (mouse, keyboard) => {
                    if let Ok(mouse) = mouse {
                        let _ = unsafe { UnhookWindowsHookEx(mouse) };
                    }
                    if let Ok(keyboard) = keyboard {
                        let _ = unsafe { UnhookWindowsHookEx(keyboard) };
                    }
                    let _ = ready.send(Err(()));
                    return;
                }
            };
            seed_last_real();
            refresh_window_cache();
            let mut message = MSG::default();
            // Create this thread's message queue before the parent may post
            // WM_QUIT to it.
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let _ = unsafe { UnhookWindowsHookEx(keyboard) };
            let _ = unsafe { UnhookWindowsHookEx(mouse) };
            HOOKS_ACTIVE.store(false, Ordering::Release);
            reset_hotkey();
        }

        impl IdleSource for WindowsIdle {
            fn since_local_input(&self) -> Option<Duration> {
                if !HOOKS_ACTIVE.load(Ordering::Acquire) {
                    // No hardware-only clock: refuse rather than let injected
                    // events pass as the person's own.
                    return Some(Duration::ZERO);
                }
                let last = HOOK_LAST_REAL_MS.load(Ordering::Acquire);
                if last == 0 {
                    return None;
                }
                let now = unsafe { GetTickCount64() };
                Some(Duration::from_millis(now.saturating_sub(last)))
            }

            fn begin(&self) -> bool {
                Self::start()
            }

            fn end(&self) {
                Self::stop();
            }

            fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
                Some(local_input_sender().subscribe())
            }
        }

        pub(super) fn screen_locked() -> bool {
            unsafe {
                match OpenInputDesktop(
                    windows::Win32::System::StationsAndDesktops::DESKTOP_CONTROL_FLAGS(0),
                    false,
                    DESKTOP_SWITCHDESKTOP,
                ) {
                    Ok(desktop) => {
                        let _ = CloseDesktop(desktop);
                        false
                    }
                    Err(_) => true,
                }
            }
        }

        #[allow(dead_code)]
        fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
            mutex.lock().unwrap_or_else(PoisonError::into_inner)
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn a_prechecked_window_is_cached_before_the_hook_reads_it() {
                clear_window_cache();
                assert!(cached_elevated(424_242), "a miss fails closed");
                cache_pid(424_242, false);
                assert!(!cached_elevated(424_242), "the pre-check filled it");
                clear_window_cache();
                assert!(cached_elevated(424_242), "a new grant clears the cache");
            }

            #[test]
            fn only_the_escape_down_is_allowed_on_the_release_path() {
                assert!(release_down_allowed(ControlKey::ESCAPE.0));
                assert!(!release_down_allowed(ControlKey::R.0));
                assert!(!release_down_allowed(ControlKey::META.0));
            }

            #[test]
            fn injected_and_released_events_carry_distinct_magic_tags() {
                assert_ne!(INJECT_TAG, 0);
                assert_ne!(INJECT_TAG, RELEASE_TAG);
            }

            #[test]
            fn injected_hook_events_never_count_as_local_input() {
                assert!(!keyboard_injected(KBDLLHOOKSTRUCT_FLAGS(0)));
                assert!(!keyboard_injected(KBDLLHOOKSTRUCT_FLAGS(0x01)));
                assert!(keyboard_injected(KBDLLHOOKSTRUCT_FLAGS(LLKHF_INJECTED.0)));
                assert!(keyboard_injected(KBDLLHOOKSTRUCT_FLAGS(
                    LLKHF_LOWER_IL_INJECTED.0
                )));
                assert!(!mouse_injected(0));
                assert!(mouse_injected(LLMHF_INJECTED));
                assert!(mouse_injected(LLMHF_LOWER_IL_INJECTED));
            }
        }
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use std::sync::{
            OnceLock,
            atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        };

        use core_foundation::{
            base::{CFType, TCFType},
            boolean::CFBoolean,
            dictionary::{CFDictionary, CFDictionaryRef},
            number::{CFNumber, CFNumberRef},
            string::CFString,
        };
        use core_graphics::event::{
            CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions,
            CGEventTapPlacement, CGEventType, CallbackResult, EventField,
        };
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        use core_graphics::geometry::{CGPoint, CGRect};
        use core_graphics::window::{
            copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
            kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowNumber,
            kCGWindowOwnerPID,
        };
        use hub_core::video_media::{ControlEvent, ControlKey};

        use super::super::{
            ControlAvailability, ControlPlatform, IdleSource, InjectError, InjectEvent,
            InputInjector, MonitorRect, WindowJudge,
        };

        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGPreflightPostEventAccess() -> bool;
        }

        pub(super) struct MacInjector;

        impl InputInjector for MacInjector {
            fn availability(&self) -> ControlAvailability {
                if unsafe { CGPreflightPostEventAccess() } {
                    ControlAvailability::Ready
                } else {
                    ControlAvailability::Accessibility
                }
            }

            fn platform(&self) -> ControlPlatform {
                ControlPlatform::MacOs
            }

            fn inject(&self, event: &InjectEvent) -> Result<(), InjectError> {
                let source = CGEventSource::new(CGEventSourceStateID::Private)
                    .map_err(|()| InjectError::Failed)?;
                let control = &event.event;
                let point = CGPoint {
                    x: f64::from(event.x),
                    y: f64::from(event.y),
                };
                match control.kind {
                    ControlEvent::MOVE => {
                        let event = CGEvent::new_mouse_event(
                            source,
                            CGEventType::MouseMoved,
                            point,
                            core_graphics::event::CGMouseButton::Left,
                        )
                        .map_err(|()| InjectError::Failed)?;
                        event.post(CGEventTapLocation::HID);
                    }
                    ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP => {
                        let down = control.kind == ControlEvent::BUTTON_DOWN;
                        let (kind, button) = match control.code {
                            1 if down => (
                                CGEventType::LeftMouseDown,
                                core_graphics::event::CGMouseButton::Left,
                            ),
                            1 => (
                                CGEventType::LeftMouseUp,
                                core_graphics::event::CGMouseButton::Left,
                            ),
                            2 if down => (
                                CGEventType::RightMouseDown,
                                core_graphics::event::CGMouseButton::Right,
                            ),
                            2 => (
                                CGEventType::RightMouseUp,
                                core_graphics::event::CGMouseButton::Right,
                            ),
                            3 if down => (
                                CGEventType::OtherMouseDown,
                                core_graphics::event::CGMouseButton::Center,
                            ),
                            3 => (
                                CGEventType::OtherMouseUp,
                                core_graphics::event::CGMouseButton::Center,
                            ),
                            _ => return Ok(()),
                        };
                        let event = CGEvent::new_mouse_event(source, kind, point, button)
                            .map_err(|()| InjectError::Failed)?;
                        event.post(CGEventTapLocation::HID);
                    }
                    ControlEvent::WHEEL => {
                        let event = CGEvent::new_scroll_event(
                            source,
                            core_graphics::event::ScrollEventUnit::LINE,
                            1,
                            control.x.clamp(-10, 10),
                            0,
                            0,
                        )
                        .map_err(|()| InjectError::Failed)?;
                        event.post(CGEventTapLocation::HID);
                    }
                    ControlEvent::KEY_DOWN | ControlEvent::KEY_UP => {
                        let Some(code) = keycode(ControlKey(control.code)) else {
                            return Ok(());
                        };
                        let event = CGEvent::new_keyboard_event(
                            source,
                            code,
                            control.kind == ControlEvent::KEY_DOWN,
                        )
                        .map_err(|()| InjectError::Failed)?;
                        event.set_flags(flags(control.modifiers));
                        event.post(CGEventTapLocation::HID);
                    }
                    ControlEvent::TEXT => {
                        let down = CGEvent::new_keyboard_event(source.clone(), 0, true)
                            .map_err(|()| InjectError::Failed)?;
                        down.set_string(control.text.as_str());
                        down.post(CGEventTapLocation::HID);
                        let up = CGEvent::new_keyboard_event(source, 0, false)
                            .map_err(|()| InjectError::Failed)?;
                        up.post(CGEventTapLocation::HID);
                    }
                    _ => {}
                }
                Ok(())
            }
        }

        fn flags(modifiers: u8) -> CGEventFlags {
            let mut flags = CGEventFlags::CGEventFlagNull;
            if modifiers & ControlEvent::CONTROL != 0 {
                flags |= CGEventFlags::CGEventFlagControl;
            }
            if modifiers & ControlEvent::ALT != 0 {
                flags |= CGEventFlags::CGEventFlagAlternate;
            }
            if modifiers & ControlEvent::SHIFT != 0 {
                flags |= CGEventFlags::CGEventFlagShift;
            }
            if modifiers & ControlEvent::META != 0 {
                flags |= CGEventFlags::CGEventFlagCommand;
            }
            flags
        }

        fn keycode(key: ControlKey) -> Option<u16> {
            Some(match key {
                ControlKey::ENTER => 36,
                ControlKey::BACKSPACE => 51,
                ControlKey::TAB => 48,
                ControlKey::ESCAPE => 53,
                ControlKey::ARROW_LEFT => 123,
                ControlKey::ARROW_RIGHT => 124,
                ControlKey::ARROW_UP => 126,
                ControlKey::ARROW_DOWN => 125,
                ControlKey::F1 => 122,
                ControlKey::F2 => 120,
                ControlKey::F3 => 99,
                ControlKey::F4 => 118,
                ControlKey::F5 => 96,
                ControlKey::F6 => 97,
                ControlKey::F7 => 98,
                ControlKey::F8 => 100,
                ControlKey::F9 => 101,
                ControlKey::F10 => 109,
                ControlKey::F11 => 103,
                ControlKey::F12 => 111,
                ControlKey::CONTROL => 59,
                ControlKey::ALT => 58,
                ControlKey::SHIFT => 56,
                ControlKey::META => 55,
                ControlKey::DELETE => 117,
                ControlKey::HOME => 115,
                ControlKey::END => 119,
                ControlKey::PAGE_UP => 116,
                ControlKey::PAGE_DOWN => 121,
                ControlKey::SPACE => 49,
                ControlKey::Q => 12,
                ControlKey::R => 15,
                ControlKey::X => 7,
                ControlKey::L => 37,
                ControlKey::A => 0,
                ControlKey::B => 11,
                ControlKey::C => 8,
                ControlKey::D => 2,
                ControlKey::E => 14,
                ControlKey::F => 3,
                ControlKey::G => 5,
                ControlKey::H => 4,
                ControlKey::I => 34,
                ControlKey::J => 38,
                ControlKey::K => 40,
                ControlKey::M => 46,
                ControlKey::N => 45,
                ControlKey::O => 31,
                ControlKey::P => 35,
                ControlKey::S => 1,
                ControlKey::T => 17,
                ControlKey::U => 32,
                ControlKey::V => 9,
                ControlKey::W => 13,
                ControlKey::Y => 16,
                ControlKey::Z => 6,
                _ => return None,
            })
        }

        /// The pid of the topmost on-screen window containing `(x, y)`.
        /// `None` when the list cannot be read; callers fail closed.
        fn window_pid_at(x: i32, y: i32) -> Option<u32> {
            let descriptions = copy_window_info(
                kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
                kCGNullWindowID,
            )?;
            let point = CGPoint::new(f64::from(x), f64::from(y));
            for raw in descriptions.iter() {
                // SAFETY: the array is CFArrayCopyWindowInfo's list of
                // dictionaries, each retained by the array for this loop.
                let description: CFDictionary =
                    unsafe { CFDictionary::wrap_under_get_rule(*raw as CFDictionaryRef) };
                let bounds_key = unsafe { CFString::wrap_under_get_rule(kCGWindowBounds) };
                let Some(bounds_ref) = description.find(bounds_key.as_CFTypeRef() as *const _)
                else {
                    continue;
                };
                // SAFETY: kCGWindowBounds is a CFDictionary.
                let bounds_dictionary: CFDictionary =
                    unsafe { CFDictionary::wrap_under_get_rule(*bounds_ref as CFDictionaryRef) };
                let Some(bounds) = CGRect::from_dict_representation(&bounds_dictionary) else {
                    continue;
                };
                if !super::super::point_in_bounds(
                    point.x,
                    point.y,
                    bounds.origin.x,
                    bounds.origin.y,
                    bounds.size.width,
                    bounds.size.height,
                ) {
                    continue;
                }
                let pid_key = unsafe { CFString::wrap_under_get_rule(kCGWindowOwnerPID) };
                let pid_ref = description.find(pid_key.as_CFTypeRef() as *const _);
                let pid = pid_ref.and_then(|value| {
                    // SAFETY: kCGWindowOwnerPID's value is a CFNumber.
                    let number = unsafe { CFNumber::wrap_under_get_rule(*value as CFNumberRef) };
                    number.to_i64()
                });
                let Some(pid) = pid.and_then(|pid| u32::try_from(pid).ok()) else {
                    continue;
                };
                if pid == std::process::id() {
                    let number = |key| {
                        let key = unsafe { CFString::wrap_under_get_rule(key) };
                        let value = description.find(key.as_CFTypeRef() as *const _)?;
                        // SAFETY: kCGWindowNumber, layer and alpha are numbers.
                        let number =
                            unsafe { CFNumber::wrap_under_get_rule(*value as CFNumberRef) };
                        number.to_i64()
                    };
                    // SAFETY: kCGWindowNumber is a framework CFString constant.
                    if number(unsafe { kCGWindowNumber })
                        .is_some_and(super::super::is_overlay_window_number)
                    {
                        continue;
                    }
                    // A hidden/transparent own window is not a target.
                    // SAFETY: kCGWindowAlpha is a framework CFString constant.
                    if number(unsafe { kCGWindowAlpha }).is_some_and(|alpha| alpha == 0) {
                        continue;
                    }
                }
                return Some(pid);
            }
            None
        }

        /// The centre of `pid`'s frontmost normal window (layer 0), the first
        /// of its windows in the on-screen list, which runs front to back.
        /// `None` when the list cannot be read or it shows none.
        fn front_window_centre(pid: u32) -> Option<(f64, f64)> {
            let descriptions = copy_window_info(
                kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
                kCGNullWindowID,
            )?;
            for raw in descriptions.iter() {
                // SAFETY: the array is CFArrayCopyWindowInfo's list of
                // dictionaries, each retained by the array for this loop.
                let description: CFDictionary =
                    unsafe { CFDictionary::wrap_under_get_rule(*raw as CFDictionaryRef) };
                let number = |key| {
                    let key = unsafe { CFString::wrap_under_get_rule(key) };
                    let value = description.find(key.as_CFTypeRef() as *const _)?;
                    // SAFETY: the owner pid and the layer are CFNumbers.
                    let number = unsafe { CFNumber::wrap_under_get_rule(*value as CFNumberRef) };
                    number.to_i64()
                };
                // SAFETY: framework CFString constants.
                if number(unsafe { kCGWindowOwnerPID }) != Some(i64::from(pid))
                    || number(unsafe { kCGWindowLayer }) != Some(0)
                {
                    continue;
                }
                let bounds_key = unsafe { CFString::wrap_under_get_rule(kCGWindowBounds) };
                let bounds_ref = description.find(bounds_key.as_CFTypeRef() as *const _)?;
                // SAFETY: kCGWindowBounds is a CFDictionary.
                let bounds_dictionary: CFDictionary =
                    unsafe { CFDictionary::wrap_under_get_rule(*bounds_ref as CFDictionaryRef) };
                let bounds = CGRect::from_dict_representation(&bounds_dictionary)?;
                return Some((
                    bounds.origin.x + bounds.size.width / 2.0,
                    bounds.origin.y + bounds.size.height / 2.0,
                ));
            }
            None
        }

        pub(super) struct MacWindows;

        impl WindowJudge for MacWindows {
            fn app_window_at(&self, x: i32, y: i32) -> bool {
                // A list this process cannot read is treated as ours: never
                // fail open.
                window_pid_at(x, y).is_none_or(|pid| pid == std::process::id())
            }

            fn foreground_is_app(&self) -> bool {
                use objc2_app_kit::NSWorkspace;
                let ours = i32::try_from(std::process::id()).unwrap_or(0);
                match NSWorkspace::sharedWorkspace().frontmostApplication() {
                    Some(app) => app.processIdentifier() == ours,
                    // No frontmost application: refuse rather than fail open.
                    None => true,
                }
            }

            /// Hostile audit of land/c2: the frontmost application's front
            /// window lies on the shared monitor; none, or one this process
            /// cannot read, is refused.
            fn foreground_on_monitor(&self, monitor: MonitorRect) -> bool {
                use objc2_app_kit::NSWorkspace;
                let Some(app) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
                    return false;
                };
                let Ok(pid) = u32::try_from(app.processIdentifier()) else {
                    return false;
                };
                front_window_centre(pid).is_some_and(|(x, y)| {
                    super::super::point_in_bounds(
                        x,
                        y,
                        f64::from(monitor.x),
                        f64::from(monitor.y),
                        f64::from(monitor.width),
                        f64::from(monitor.height),
                    )
                })
            }
        }

        /// 0 unknown, 1 ready, 2 failed/disabled; a failed tap is retried on
        /// the next begin rather than cached for the process lifetime.
        static TAP_STATE: AtomicU8 = AtomicU8::new(0);
        static TAP_FAILED: AtomicBool = AtomicBool::new(false);
        static TAP_RUNLOOP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static TAP_THREAD: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> =
            std::sync::Mutex::new(None);
        static TAP_EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
        static TAP_USERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static TAP_LAST_REAL_MS: AtomicU64 = AtomicU64::new(0);
        static TAP_SHIFT: AtomicBool = AtomicBool::new(false);
        static TAP_SHIFT_COUNT: AtomicU8 = AtomicU8::new(0);
        static TAP_SHIFT_LAST: AtomicU64 = AtomicU64::new(0);
        static TAP_STOP: AtomicBool = AtomicBool::new(false);
        static TAP_LOCAL: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();

        fn local_sender() -> &'static tokio::sync::watch::Sender<u64> {
            TAP_LOCAL.get_or_init(|| tokio::sync::watch::channel(0).0)
        }

        fn now_ms() -> u64 {
            TAP_EPOCH
                .get_or_init(std::time::Instant::now)
                .elapsed()
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX)
        }

        fn tap_event(ty: CGEventType, event: &CGEvent) {
            if matches!(
                ty,
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
            ) {
                TAP_STATE.store(2, Ordering::Release);
                TAP_FAILED.store(true, Ordering::Release);
                TAP_STOP.store(true, Ordering::Release);
                return;
            }
            if TAP_USERS.load(Ordering::Acquire) == 0 {
                return;
            }
            let ours = i64::from(std::process::id());
            if event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) == ours {
                return;
            }
            let now = now_ms();
            TAP_LAST_REAL_MS.store(now, Ordering::Release);
            local_sender().send_modify(|tick| *tick = tick.wrapping_add(1));
            let flags = event.get_flags();
            match ty {
                CGEventType::FlagsChanged => {
                    let shift = flags.contains(CGEventFlags::CGEventFlagShift);
                    let was = TAP_SHIFT.swap(shift, Ordering::AcqRel);
                    if shift && !was {
                        let (count, last, fired) = super::super::shift_streak(
                            TAP_SHIFT_COUNT.load(Ordering::Acquire),
                            TAP_SHIFT_LAST.load(Ordering::Acquire),
                            now,
                        );
                        TAP_SHIFT_COUNT.store(count, Ordering::Release);
                        TAP_SHIFT_LAST.store(last, Ordering::Release);
                        if fired {
                            TAP_STOP.store(true, Ordering::Release);
                        }
                    }
                }
                CGEventType::KeyDown => {
                    let key = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
                    if key == 1
                        && flags.contains(CGEventFlags::CGEventFlagControl)
                        && flags.contains(CGEventFlags::CGEventFlagAlternate)
                        && flags.contains(CGEventFlags::CGEventFlagShift)
                    {
                        TAP_STOP.store(true, Ordering::Release);
                    }
                }
                _ => {}
            }
        }

        /// A session event tap judges real input by its source process: our
        /// own posted events never count. A missing tap refuses control.
        fn stop_old_tap() {
            let run_loop = TAP_RUNLOOP.swap(0, Ordering::AcqRel) as *mut std::ffi::c_void;
            if !run_loop.is_null() {
                // SAFETY: the pointer is the run loop the tap thread stored.
                let run_loop: core_foundation::runloop::CFRunLoop =
                    unsafe { TCFType::wrap_under_get_rule(run_loop as *mut _) };
                run_loop.stop();
            }
            if let Some(thread) = TAP_THREAD
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                let _ = thread.join();
            }
        }

        fn ensure_tap() -> bool {
            if TAP_STATE.load(Ordering::Acquire) == 1 {
                return true;
            }
            stop_old_tap();
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let installed = sender.clone();
            if let Ok(thread) = std::thread::Builder::new()
                .name("screen-share-mac-input-tap".to_owned())
                .spawn(move || {
                    let result = CGEventTap::with_enabled(
                        CGEventTapLocation::Session,
                        CGEventTapPlacement::HeadInsertEventTap,
                        CGEventTapOptions::ListenOnly,
                        vec![
                            CGEventType::KeyDown,
                            CGEventType::KeyUp,
                            CGEventType::FlagsChanged,
                            CGEventType::MouseMoved,
                            CGEventType::LeftMouseDown,
                            CGEventType::LeftMouseUp,
                            CGEventType::RightMouseDown,
                            CGEventType::RightMouseUp,
                            CGEventType::OtherMouseDown,
                            CGEventType::OtherMouseUp,
                            CGEventType::LeftMouseDragged,
                            CGEventType::RightMouseDragged,
                            CGEventType::OtherMouseDragged,
                            CGEventType::ScrollWheel,
                        ],
                        |_proxy, ty, event| {
                            tap_event(ty, event);
                            CallbackResult::Keep
                        },
                        || {
                            let run_loop = core_foundation::runloop::CFRunLoop::get_current();
                            TAP_RUNLOOP
                                .store(run_loop.as_concrete_TypeRef() as usize, Ordering::Release);
                            let _ = installed.send(true);
                            core_foundation::runloop::CFRunLoop::run_current();
                        },
                    );
                    if result.is_err() {
                        let _ = sender.send(false);
                    }
                })
            {
                *TAP_THREAD
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(thread);
            }
            let ready = receiver.recv().unwrap_or(false);
            TAP_STATE.store(if ready { 1 } else { 2 }, Ordering::Release);
            ready
        }

        pub(super) fn take_stop() -> bool {
            TAP_STOP.swap(false, Ordering::AcqRel)
        }

        /// A tap disabled by timeout/user input: end control and try again on
        /// the next grant.
        pub(super) fn take_failure() -> bool {
            TAP_FAILED.swap(false, Ordering::AcqRel)
        }

        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
        }

        pub(super) fn screen_locked() -> bool {
            // SAFETY: the session dictionary is a create-rule CFDictionary.
            unsafe {
                let dictionary = CGSessionCopyCurrentDictionary();
                if dictionary.is_null() {
                    return true;
                }
                let dictionary: CFDictionary = TCFType::wrap_under_create_rule(dictionary);
                let key = CFString::from_static_string("CGSSessionScreenIsLocked");
                dictionary
                    .find(key.as_CFTypeRef() as *const _)
                    .and_then(|value| {
                        // SAFETY: find returns a value owned by the live dictionary; wrapping
                        // retains it for the downcast.
                        CFType::wrap_under_get_rule(*value).downcast::<CFBoolean>()
                    })
                    .is_some_and(bool::from)
            }
        }

        #[derive(Default)]
        pub(super) struct MacIdle;

        impl IdleSource for MacIdle {
            fn since_local_input(&self) -> Option<std::time::Duration> {
                if TAP_USERS.load(Ordering::Acquire) == 0 {
                    return Some(std::time::Duration::ZERO);
                }
                let last = TAP_LAST_REAL_MS.load(Ordering::Acquire);
                if last == 0 {
                    return None;
                }
                Some(std::time::Duration::from_millis(
                    now_ms().saturating_sub(last),
                ))
            }

            fn begin(&self) -> bool {
                if !ensure_tap() {
                    return false;
                }
                TAP_USERS.fetch_add(1, Ordering::AcqRel);
                true
            }

            fn end(&self) {
                let _ = TAP_USERS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |users| {
                    users.checked_sub(1)
                });
            }

            fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
                Some(local_sender().subscribe())
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::{
            collections::BTreeSet,
            sync::{
                Arc, Mutex, MutexGuard, PoisonError,
                atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
                mpsc,
            },
            thread,
            time::Duration,
        };

        use hub_core::video_media::{ControlEvent, ControlKey};
        use x11rb::connection::{Connection, RequestConnection};
        use x11rb::protocol::{
            Event,
            xinput::{ConnectionExt as XinputConnectionExt, EventMask, XIEventMask},
            xproto::ConnectionExt as _,
        };

        use super::super::{
            ControlAvailability, ControlPlatform, IdleSource, InjectError, InjectEvent,
            InputInjector, WindowJudge,
        };

        struct X11 {
            connection: x11rb::rust_connection::RustConnection,
            root: u32,
        }

        pub(super) struct X11Injector {
            connection: Mutex<Option<X11>>,
            raw: Arc<X11Raw>,
        }

        impl X11Injector {
            pub(super) fn new(raw: Arc<X11Raw>) -> Self {
                Self {
                    connection: Mutex::new(None),
                    raw,
                }
            }

            fn with<T>(
                &self,
                action: impl FnOnce(&X11) -> Result<T, InjectError>,
            ) -> Result<T, InjectError> {
                let mut held = lock(&self.connection);
                if held.is_none() {
                    let (connection, screen) =
                        x11rb::connect(None).map_err(|_| InjectError::Unavailable)?;
                    let root = connection.setup().roots[screen].root;
                    *held = Some(X11 { connection, root });
                }
                action(held.as_ref().expect("a connection"))
            }
        }

        impl InputInjector for X11Injector {
            fn availability(&self) -> ControlAvailability {
                let xtest = self
                    .with(|connection| {
                        connection
                            .connection
                            .extension_information(x11rb::protocol::xtest::X11_EXTENSION_NAME)
                            .map_err(|_| InjectError::Unavailable)
                            .and_then(|info| info.ok_or(InjectError::Unavailable))
                    })
                    .is_ok();
                if xtest && self.raw.available() {
                    ControlAvailability::Ready
                } else {
                    ControlAvailability::Unsupported
                }
            }

            fn platform(&self) -> ControlPlatform {
                ControlPlatform::Linux
            }

            fn inject(&self, event: &InjectEvent) -> Result<(), InjectError> {
                self.with(|x11| {
                    let control = &event.event;
                    let xtest = |kind: u8, detail: u8, x: i16, y: i16| {
                        x11rb::protocol::xtest::fake_input(
                            &x11.connection,
                            kind,
                            detail,
                            0,
                            x11.root,
                            x,
                            y,
                            0,
                        )
                        .and_then(|_| x11.connection.flush())
                        .map_err(|_| InjectError::Failed)
                    };
                    match control.kind {
                        ControlEvent::MOVE => xtest(6, 0, clamp_i16(event.x), clamp_i16(event.y)),
                        ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP => {
                            let Some(button) = super::super::x11_button(control.code) else {
                                return Ok(());
                            };
                            let kind = if control.kind == ControlEvent::BUTTON_DOWN {
                                4
                            } else {
                                5
                            };
                            xtest(kind, button, 0, 0)
                        }
                        ControlEvent::WHEEL => {
                            let Some((button, clicks)) = super::super::x11_wheel(control.x) else {
                                return Ok(());
                            };
                            for _ in 0..clicks {
                                xtest(4, button, 0, 0)?;
                                xtest(5, button, 0, 0)?;
                            }
                            Ok(())
                        }
                        ControlEvent::KEY_DOWN | ControlEvent::KEY_UP => {
                            let Some(keycode) = keycode(x11, ControlKey(control.code)) else {
                                return Ok(());
                            };
                            xtest(
                                if control.kind == ControlEvent::KEY_DOWN {
                                    2
                                } else {
                                    3
                                },
                                keycode,
                                0,
                                0,
                            )
                        }
                        // XTest has no Unicode text; a temporary keysym
                        // mapping would be needed. A later Linux backend can
                        // add it; the sharer's shortcut and pointer control
                        // still work.
                        ControlEvent::TEXT => Ok(()),
                        _ => Ok(()),
                    }
                })
            }
        }

        fn clamp_i16(value: i32) -> i16 {
            i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0)
        }

        fn keycode(x11: &X11, key: ControlKey) -> Option<u8> {
            let keysym: u32 = match key {
                ControlKey::ENTER => 0xff0d,
                ControlKey::BACKSPACE => 0xff08,
                ControlKey::TAB => 0xff09,
                ControlKey::ESCAPE => 0xff1b,
                ControlKey::ARROW_LEFT => 0xff51,
                ControlKey::ARROW_RIGHT => 0xff53,
                ControlKey::ARROW_UP => 0xff52,
                ControlKey::ARROW_DOWN => 0xff54,
                ControlKey::F1 => 0xffbe,
                ControlKey::F2 => 0xffbf,
                ControlKey::F3 => 0xffc0,
                ControlKey::F4 => 0xffc1,
                ControlKey::F5 => 0xffc2,
                ControlKey::F6 => 0xffc3,
                ControlKey::F7 => 0xffc4,
                ControlKey::F8 => 0xffc5,
                ControlKey::F9 => 0xffc6,
                ControlKey::F10 => 0xffc7,
                ControlKey::F11 => 0xffc8,
                ControlKey::F12 => 0xffc9,
                ControlKey::CONTROL => 0xffe3,
                ControlKey::ALT => 0xffe9,
                ControlKey::SHIFT => 0xffe1,
                ControlKey::META => 0xffeb,
                ControlKey::DELETE => 0xffff,
                ControlKey::HOME => 0xff50,
                ControlKey::END => 0xff57,
                ControlKey::PAGE_UP => 0xff55,
                ControlKey::PAGE_DOWN => 0xff56,
                ControlKey::SPACE => 0x20,
                ControlKey::Q => 0x71,
                ControlKey::R => 0x72,
                ControlKey::X => 0x78,
                ControlKey::L => 0x6c,
                ControlKey::A => 0x61,
                ControlKey::B => 0x62,
                ControlKey::C => 0x63,
                ControlKey::D => 0x64,
                ControlKey::E => 0x65,
                ControlKey::F => 0x66,
                ControlKey::G => 0x67,
                ControlKey::H => 0x68,
                ControlKey::I => 0x69,
                ControlKey::J => 0x6a,
                ControlKey::K => 0x6b,
                ControlKey::M => 0x6d,
                ControlKey::N => 0x6e,
                ControlKey::O => 0x6f,
                ControlKey::P => 0x70,
                ControlKey::S => 0x73,
                ControlKey::T => 0x74,
                ControlKey::U => 0x75,
                ControlKey::V => 0x76,
                ControlKey::W => 0x77,
                ControlKey::Y => 0x79,
                ControlKey::Z => 0x7a,
                _ => return None,
            };
            let setup = x11.connection.setup();
            let min = setup.min_keycode;
            let count = setup.max_keycode.saturating_sub(min).saturating_add(1);
            let mapping = x11
                .connection
                .get_keyboard_mapping(min, count)
                .ok()?
                .reply()
                .ok()?;
            super::super::keycode_in_mapping(
                &mapping.keysyms,
                usize::from(mapping.keysyms_per_keycode),
                min,
                keysym,
            )
        }

        #[derive(Default)]
        pub(super) struct X11Windows {
            connection: Mutex<Option<x11rb::rust_connection::RustConnection>>,
        }

        impl X11Windows {
            fn with<T>(
                &self,
                action: impl FnOnce(&x11rb::rust_connection::RustConnection, u32) -> Option<T>,
            ) -> Option<T> {
                use x11rb::connection::Connection;
                let mut held = lock(&self.connection);
                if held.is_none() {
                    *held = x11rb::connect(None).ok().map(|(connection, _)| connection);
                }
                let connection = held.as_ref()?;
                let root = connection.setup().roots[0].root;
                action(connection, root)
            }
        }

        /// The `_NET_WM_PID` of a window itself, if it sets one.
        fn pid_of(connection: &x11rb::rust_connection::RustConnection, window: u32) -> Option<u32> {
            use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
            if window == 0 {
                return None;
            }
            let atom = connection
                .intern_atom(false, b"_NET_WM_PID")
                .ok()?
                .reply()
                .ok()?
                .atom;
            connection
                .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
                .ok()?
                .reply()
                .ok()?
                .value32()
                .and_then(|mut values| values.next())
        }

        /// The nearest ancestor-or-self that names its process. Apps set
        /// `_NET_WM_PID` on the client window, not on every child.
        fn has_property(
            connection: &x11rb::rust_connection::RustConnection,
            window: u32,
            name: &[u8],
        ) -> bool {
            use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
            let Ok(atom) = connection.intern_atom(false, name) else {
                return false;
            };
            let Ok(atom) = atom.reply() else {
                return false;
            };
            connection
                .get_property(false, window, atom.atom, AtomEnum::ANY, 0, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| reply.format != 0)
        }

        fn state_above(connection: &x11rb::rust_connection::RustConnection, window: u32) -> bool {
            use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
            let Ok(state) = connection.intern_atom(false, b"_NET_WM_STATE") else {
                return false;
            };
            let Ok(above) = connection.intern_atom(false, b"_NET_WM_STATE_ABOVE") else {
                return false;
            };
            let (Ok(state), Ok(above)) = (state.reply(), above.reply()) else {
                return false;
            };
            connection
                .get_property(false, window, state.atom, AtomEnum::ATOM, 0, 64)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| {
                    reply
                        .value32()
                        .is_some_and(|mut atoms| atoms.any(|atom| atom == above.atom))
                })
        }

        fn is_own_overlay(
            connection: &x11rb::rust_connection::RustConnection,
            window: u32,
        ) -> bool {
            // A reparenting WM owns the frame: resolve its client first, so
            // the glow/pill are recognised by the client's pid and state.
            let client = client_with_wm_state(connection, window).unwrap_or(window);
            let ours = pid_of(connection, client).is_some_and(|pid| pid == std::process::id());
            super::super::x11_overlay_window(
                ours,
                state_above(connection, client) || state_above(connection, window),
            )
        }

        fn client_with_wm_state(
            connection: &x11rb::rust_connection::RustConnection,
            window: u32,
        ) -> Option<u32> {
            use x11rb::protocol::xproto::ConnectionExt as _;
            fn descend(
                connection: &x11rb::rust_connection::RustConnection,
                window: u32,
                depth: u8,
            ) -> Option<u32> {
                if has_property(connection, window, b"WM_STATE") {
                    return Some(window);
                }
                if depth == 0 || window == 0 {
                    return None;
                }
                let tree = connection.query_tree(window).ok()?.reply().ok()?;
                for child in tree.children {
                    if let Some(client) = descend(connection, child, depth - 1) {
                        return Some(client);
                    }
                }
                None
            }
            descend(connection, window, 16)
        }

        fn client_pid(
            connection: &x11rb::rust_connection::RustConnection,
            window: u32,
        ) -> Option<u32> {
            use x11rb::protocol::xproto::ConnectionExt as _;
            let mut current = window;
            for _ in 0..64 {
                if let Some(pid) = pid_of(connection, current) {
                    return Some(pid);
                }
                if current == 0 {
                    return None;
                }
                let tree = connection.query_tree(current).ok()?.reply().ok()?;
                if tree.parent == 0 || tree.parent == current {
                    return None;
                }
                current = tree.parent;
            }
            None
        }

        /// The deepest mapped window under `(x, y)` in the root's coordinate
        /// space, then its client pid. Fails closed at the callers.
        fn window_pid_at(
            connection: &x11rb::rust_connection::RustConnection,
            root: u32,
            x: i32,
            y: i32,
        ) -> Option<u32> {
            use x11rb::protocol::xproto::{ConnectionExt as _, MapState};
            let source_x = i16::try_from(x).ok()?;
            let source_y = i16::try_from(y).ok()?;
            let mut window = root;
            let mut top = root;
            let (mut px, mut py) = (source_x, source_y);
            for _ in 0..64 {
                let tree = connection.query_tree(window).ok()?.reply().ok()?;
                let mut found = None;
                // QueryTree lists bottom to top: the last containing child
                // is the one the point actually reaches.
                for child in tree.children.iter().rev() {
                    if is_own_overlay(connection, *child) {
                        continue;
                    }
                    let attributes = connection
                        .get_window_attributes(*child)
                        .ok()
                        .and_then(|cookie| cookie.reply().ok());
                    if attributes
                        .is_none_or(|attributes| attributes.map_state != MapState::VIEWABLE)
                    {
                        continue;
                    }
                    let Some(geometry) = connection
                        .get_geometry(*child)
                        .ok()
                        .and_then(|cookie| cookie.reply().ok())
                    else {
                        continue;
                    };
                    let Some(point) = connection
                        .translate_coordinates(window, *child, px, py)
                        .ok()
                        .and_then(|cookie| cookie.reply().ok())
                    else {
                        continue;
                    };
                    if super::super::point_in_bounds(
                        f64::from(point.dst_x),
                        f64::from(point.dst_y),
                        0.0,
                        0.0,
                        f64::from(geometry.width),
                        f64::from(geometry.height),
                    ) {
                        found = Some((*child, point.dst_x, point.dst_y));
                        break;
                    }
                }
                let Some((child, next_x, next_y)) = found else {
                    break;
                };
                if window == root {
                    top = child;
                }
                window = child;
                px = next_x;
                py = next_y;
            }
            let client = client_with_wm_state(connection, top)?;
            pid_of(connection, client)
        }

        impl WindowJudge for X11Windows {
            fn app_window_at(&self, x: i32, y: i32) -> bool {
                // A point whose owner cannot be read is treated as ours:
                // never fail open.
                self.with(|connection, root| window_pid_at(connection, root, x, y))
                    .is_none_or(|pid| pid == std::process::id())
            }

            fn foreground_is_app(&self) -> bool {
                use x11rb::protocol::xproto::ConnectionExt as _;
                match self.with(|connection, _root| {
                    let focus = connection.get_input_focus().ok()?.reply().ok()?.focus;
                    client_pid(connection, focus)
                }) {
                    Some(pid) => pid == std::process::id(),
                    // No focus or no owner: refuse rather than fail open.
                    _ => true,
                }
            }

            /// Hostile audit of land/c2: the focused window's centre lies on the
            /// shared monitor. No focus (none or pointer-root) or a window whose
            /// place cannot be read is refused.
            fn foreground_on_monitor(&self, monitor: super::super::MonitorRect) -> bool {
                use x11rb::protocol::xproto::ConnectionExt as _;
                // Under Wayland, X11 sees only XWayland windows and not the
                // real focus: refuse.
                if super::wayland_session() {
                    return false;
                }
                self.with(|connection, root| {
                    let focus = connection.get_input_focus().ok()?.reply().ok()?.focus;
                    if focus <= 1 {
                        return None;
                    }
                    let geometry = connection.get_geometry(focus).ok()?.reply().ok()?;
                    let origin = connection
                        .translate_coordinates(focus, root, 0, 0)
                        .ok()?
                        .reply()
                        .ok()?;
                    let x = i32::from(origin.dst_x) + i32::from(geometry.width) / 2;
                    let y = i32::from(origin.dst_y) + i32::from(geometry.height) / 2;
                    Some(super::super::point_in_bounds(
                        f64::from(x),
                        f64::from(y),
                        f64::from(monitor.x),
                        f64::from(monitor.y),
                        f64::from(monitor.width),
                        f64::from(monitor.height),
                    ))
                })
                .unwrap_or(false)
            }
        }

        struct X11RawState {
            active: AtomicBool,
            last_real_ms: AtomicU64,
            epoch: std::time::Instant,
            /// The XTEST slave device ids: their raw events are ours.
            xtest: Mutex<BTreeSet<u16>>,
            hotkey_mask: AtomicU32,
            shift_count: AtomicU8,
            shift_last_ms: AtomicU64,
        }

        /// The X11 hardware-input clock: XInput2 raw events from real devices,
        /// which XTest-injected events do not produce. If XI2 is missing the
        /// gate refuses control rather than silently disabling the rule.
        pub(super) struct X11Raw {
            state: Arc<X11RawState>,
            worker: Mutex<Option<thread::JoinHandle<()>>>,
            available: AtomicU8,
            users: AtomicU8,
        }

        impl Default for X11Raw {
            fn default() -> Self {
                Self {
                    state: Arc::new(X11RawState {
                        active: AtomicBool::new(false),
                        last_real_ms: AtomicU64::new(0),
                        epoch: std::time::Instant::now(),
                        xtest: Mutex::new(BTreeSet::new()),
                        hotkey_mask: AtomicU32::new(0),
                        shift_count: AtomicU8::new(0),
                        shift_last_ms: AtomicU64::new(0),
                    }),
                    worker: Mutex::new(None),
                    available: AtomicU8::new(0),
                    users: AtomicU8::new(0),
                }
            }
        }

        impl X11Raw {
            fn available(&self) -> bool {
                match self.available.load(Ordering::Acquire) {
                    1 => return true,
                    2 => return false,
                    _ => {}
                }
                let ready = x11rb::connect(None).is_ok_and(|(connection, _)| {
                    connection
                        .extension_information(x11rb::protocol::xinput::X11_EXTENSION_NAME)
                        .ok()
                        .flatten()
                        .is_some()
                });
                self.available
                    .store(if ready { 1 } else { 2 }, Ordering::Release);
                ready
            }

            fn start(&self) -> bool {
                let mut held = lock(&self.worker);
                let users = self.users.load(Ordering::Acquire);
                if users > 0 {
                    self.users.store(users.saturating_add(1), Ordering::Release);
                    return true;
                }
                let (ready, installed) = mpsc::sync_channel(1);
                let state = Arc::clone(&self.state);
                let join = match thread::Builder::new()
                    .name("screen-share-x11-raw-input".to_owned())
                    .spawn(move || run_raw_input(state, ready))
                {
                    Ok(join) => join,
                    Err(_) => return false,
                };
                match installed.recv() {
                    Ok(true) => {
                        self.users.store(1, Ordering::Release);
                        *held = Some(join);
                        true
                    }
                    _ => {
                        self.state.active.store(false, Ordering::Release);
                        let _ = join.join();
                        false
                    }
                }
            }

            fn stop(&self) {
                let users = self.users.load(Ordering::Acquire);
                if users == 0 {
                    return;
                }
                if users > 1 {
                    self.users.store(users - 1, Ordering::Release);
                    return;
                }
                self.users.store(0, Ordering::Release);
                self.state.active.store(false, Ordering::Release);
                if let Some(worker) = lock(&self.worker).take() {
                    let _ = worker.join();
                }
                self.state.last_real_ms.store(0, Ordering::Release);
            }
        }

        fn xtest_device_ids(connection: &x11rb::rust_connection::RustConnection) -> BTreeSet<u16> {
            let Ok(reply) = connection.xinput_xi_query_device(0_u16) else {
                return BTreeSet::new();
            };
            let Ok(reply) = reply.reply() else {
                return BTreeSet::new();
            };
            reply
                .infos
                .into_iter()
                .filter(|device| {
                    device
                        .name
                        .windows(b"XTEST".len())
                        .any(|window| window == b"XTEST".as_slice())
                })
                .map(|device| device.deviceid)
                .collect()
        }

        fn note_x11_key(state: &X11RawState, keycode: u16, down: bool) {
            let (bit, vk, shift) = match keycode {
                50 | 62 => (1_u32, 0x10_u32, true),
                37 | 105 => (2, 0x11, false),
                64 | 108 => (4, 0x12, false),
                39 => (8, 0x53, false),
                _ => return,
            };
            let mask = state.hotkey_mask.load(Ordering::Acquire);
            let was_down = mask & bit != 0;
            let next = if down { mask | bit } else { mask & !bit };
            state.hotkey_mask.store(next, Ordering::Release);
            let now = u64::try_from(state.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
            if down && vk == 0x53 && !was_down && next & 0b1111 == 0b1111 {
                HOTKEY_FIRED.store(true, Ordering::Release);
            }
            if down && shift && !was_down {
                let (count, last, fired) = super::super::shift_streak(
                    state.shift_count.load(Ordering::Acquire),
                    state.shift_last_ms.load(Ordering::Acquire),
                    now,
                );
                state.shift_count.store(count, Ordering::Release);
                state.shift_last_ms.store(last, Ordering::Release);
                if fired {
                    HOTKEY_FIRED.store(true, Ordering::Release);
                }
            }
        }

        static HOTKEY_FIRED: AtomicBool = AtomicBool::new(false);

        pub(super) fn take_hotkey() -> bool {
            HOTKEY_FIRED.swap(false, Ordering::AcqRel)
        }

        static LOCK_CONNECTION: Mutex<Option<x11rb::rust_connection::RustConnection>> =
            Mutex::new(None);

        pub(super) fn screen_locked() -> bool {
            use x11rb::connection::Connection;
            use x11rb::protocol::screensaver::ConnectionExt as _;
            let mut held = lock(&LOCK_CONNECTION);
            if held.is_none() {
                *held = x11rb::connect(None).ok().map(|(connection, _)| connection);
            }
            let Some(connection) = held.as_ref() else {
                return true;
            };
            let root = connection.setup().roots[0].root;
            connection
                .screensaver_query_info(root)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_none_or(|reply| reply.state != 0)
        }

        fn run_raw_input(state: Arc<X11RawState>, ready: mpsc::SyncSender<bool>) {
            let Ok((connection, screen)) = x11rb::connect(None) else {
                let _ = ready.send(false);
                return;
            };
            let xinput = connection
                .extension_information(x11rb::protocol::xinput::X11_EXTENSION_NAME)
                .ok()
                .flatten();
            if xinput.is_none() {
                let _ = ready.send(false);
                return;
            }
            // XI2 requests need the version announced first; without 2.0 the
            // raw events never come and local input would never win.
            let version = connection
                .xinput_xi_query_version(2, 0)
                .ok()
                .and_then(|cookie| cookie.reply().ok());
            if version.is_none_or(|version| version.major_version < 2) {
                let _ = ready.send(false);
                return;
            }
            let root = connection.setup().roots[screen].root;
            let mask = [EventMask {
                // XIAllMasterDevices: raw events from real devices, not XTest.
                deviceid: 1,
                mask: vec![
                    XIEventMask::RAW_MOTION
                        | XIEventMask::RAW_KEY_PRESS
                        | XIEventMask::RAW_KEY_RELEASE
                        | XIEventMask::RAW_BUTTON_PRESS,
                ],
            }];
            // A void request's error arrives later: check it, so a refused
            // selection refuses control instead of leaving the clock deaf.
            if connection
                .xinput_xi_select_events(root, &mask)
                .ok()
                .and_then(|cookie| cookie.check().ok())
                .is_none()
            {
                let _ = ready.send(false);
                return;
            }
            *lock(&state.xtest) = xtest_device_ids(&connection);
            state.active.store(true, Ordering::Release);
            let _ = ready.send(true);
            while state.active.load(Ordering::Acquire) {
                match connection.poll_for_event() {
                    Ok(Some(event)) => match event {
                        Event::XinputRawMotion(event) => {
                            if !lock(&state.xtest).contains(&event.sourceid) {
                                let elapsed = u64::try_from(state.epoch.elapsed().as_millis())
                                    .unwrap_or(u64::MAX);
                                state.last_real_ms.store(elapsed, Ordering::Release);
                            }
                        }
                        Event::XinputRawKeyPress(event) => {
                            if !lock(&state.xtest).contains(&event.sourceid) {
                                let elapsed = u64::try_from(state.epoch.elapsed().as_millis())
                                    .unwrap_or(u64::MAX);
                                state.last_real_ms.store(elapsed, Ordering::Release);
                                note_x11_key(
                                    &state,
                                    u16::try_from(event.detail).unwrap_or(0),
                                    true,
                                );
                            }
                        }
                        Event::XinputRawKeyRelease(event) => {
                            if !lock(&state.xtest).contains(&event.sourceid) {
                                note_x11_key(
                                    &state,
                                    u16::try_from(event.detail).unwrap_or(0),
                                    false,
                                );
                            }
                        }
                        Event::XinputRawButtonPress(event) => {
                            if !lock(&state.xtest).contains(&event.sourceid) {
                                let elapsed = u64::try_from(state.epoch.elapsed().as_millis())
                                    .unwrap_or(u64::MAX);
                                state.last_real_ms.store(elapsed, Ordering::Release);
                            }
                        }
                        _ => {}
                    },
                    Ok(None) => thread::sleep(Duration::from_millis(5)),
                    Err(_) => break,
                }
            }
            state.active.store(false, Ordering::Release);
        }

        pub(super) struct X11Idle {
            raw: Arc<X11Raw>,
        }

        impl X11Idle {
            pub(super) fn new(raw: Arc<X11Raw>) -> Self {
                Self { raw }
            }
        }

        impl IdleSource for X11Idle {
            fn since_local_input(&self) -> Option<Duration> {
                if !self.raw.state.active.load(Ordering::Acquire) {
                    // No hardware-only clock: block rather than mistake XTest
                    // events for the person's input.
                    return Some(Duration::ZERO);
                }
                let last = self.raw.state.last_real_ms.load(Ordering::Acquire);
                if last == 0 {
                    return None;
                }
                let elapsed =
                    u64::try_from(self.raw.state.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
                Some(Duration::from_millis(elapsed.saturating_sub(last)))
            }

            fn begin(&self) -> bool {
                self.raw.start()
            }

            fn end(&self) {
                self.raw.stop();
            }

            fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
                None
            }
        }

        impl Drop for X11Idle {
            fn drop(&mut self) {
                self.raw.stop();
            }
        }

        fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
            mutex.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_quick_shifts_fire_and_a_held_shift_counts_once() {
        // A press, a release, then two more presses within the window.
        let (count, last, fired) = shift_streak(0, 0, 1_000);
        assert_eq!((count, fired), (1, false));
        let (count, last, fired) = shift_streak(count, last, 1_200);
        assert_eq!((count, fired), (2, false));
        let (count, last, fired) = shift_streak(count, last, 1_400);
        assert_eq!((count, fired), (0, true));
        // Key repeat of a held shift is not a new press: note_key only calls
        // this when the mask's shift bit was clear.
        let (count, _, fired) = shift_streak(count, last, 1_500);
        assert_eq!((count, fired), (1, false));
        // A slow press starts over and never fires.
        let (count, last, fired) = shift_streak(2, 1_000, 2_000);
        assert_eq!((count, fired), (1, false));
        let _ = (count, last);
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    #[tokio::test(start_paused = true)]
    async fn the_control_watch_sleeps_until_a_session_exists() {
        let (sender, mut receiver) = tokio::sync::watch::channel(false);
        let waiting =
            tokio::spawn(async move { platform::wait_for_control_session(&mut receiver).await });
        tokio::time::sleep(std::time::Duration::from_secs(3_600)).await;
        assert!(!waiting.is_finished(), "the watch polls nothing while idle");
        sender.send_replace(true);
        assert!(waiting.await.unwrap());
        let mut active = sender.subscribe();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                platform::wait_for_control_session(&mut active)
            )
            .await
            .unwrap()
        );
    }

    #[test]
    fn a_screen_lock_and_the_hotkey_are_their_own_stops() {
        use hub_app::ControlEnd;
        assert_eq!(
            platform::reason_of(LocalStop::ScreenLocked),
            ControlEnd::ScreenLocked
        );
        assert_eq!(platform::reason_of(LocalStop::Hotkey), ControlEnd::Hotkey);
        assert_eq!(
            platform::reason_of(LocalStop::HookLost),
            ControlEnd::HookLost
        );
    }

    #[test]
    fn a_dead_hook_is_seen_when_input_moves_but_stamps_do_not() {
        assert!(hook_stalled(10_000, 12_500));
        assert!(!hook_stalled(10_000, 10_500));
        assert!(!hook_stalled(10_000, 9_000));
        assert!(
            hook_stalled(10_000, 130_000),
            "120 s of silence still fires"
        );
        assert!(hook_stalled(0xffff_ff00, 0x1_0000_0400));
    }

    #[test]
    fn a_collapsed_virtual_desktop_never_divides_by_zero() {
        assert_eq!(normalise_virtual_coord(0, 0, 1), 0);
        assert_eq!(normalise_virtual_coord(5, 0, 0), 0);
        assert_eq!(normalise_virtual_coord(500, 0, -3), 0);
        assert_eq!(normalise_virtual_coord(0, 0, 1_920), 0);
        assert_eq!(normalise_virtual_coord(1_919, 0, 1_920), 65_535);
        assert_eq!(normalise_virtual_coord(-1_920, -1_920, 3_840), 0);
        assert_eq!(normalise_virtual_coord(i32::MAX, i32::MIN, 3_840), 65_535);
    }

    #[test]
    fn the_last_input_tick_survives_the_32_bit_wrap() {
        // 49.7 days in: the 32-bit tick wrapped to 10 while the input was at
        // u32::MAX - 5, 16 ms ago.
        let now = (1_u64 << 32) + 10;
        assert_eq!(last_input_ms(now, u32::MAX - 5), now - 16);
        assert_eq!(last_input_ms(5_000, 4_000), 4_000);
        assert_eq!(last_input_ms(5_000, 5_000), 5_000);
    }

    #[test]
    fn an_empty_keyboard_mapping_maps_nothing() {
        assert_eq!(keycode_in_mapping(&[], 0, 8, 0x61), None);
        assert_eq!(keycode_in_mapping(&[0x61, 0x41], 0, 8, 0x61), None);
        assert_eq!(
            keycode_in_mapping(&[0xff0d, 0, 0x61, 0x41], 2, 8, 0x61),
            Some(9)
        );
        assert_eq!(keycode_in_mapping(&[0x61], 1, 8, 0x62), None);
    }

    #[test]
    fn x11_buttons_and_wheels_map_exactly() {
        assert_eq!(x11_button(1), Some(1));
        assert_eq!(x11_button(2), Some(3), "right is X11 button 3");
        assert_eq!(x11_button(3), Some(2), "middle is X11 button 2");
        for code in [0, 4, 5, 9, u16::MAX] {
            assert_eq!(x11_button(code), None, "{code} is never a scroll");
        }
        assert_eq!(x11_wheel(0), None);
        assert_eq!(x11_wheel(3), Some((4, 3)));
        assert_eq!(x11_wheel(-30), Some((5, 10)));
    }

    #[test]
    fn the_unverified_platform_flag_is_exact() {
        assert!(unverified_platform_allowed(Some("1")));
        assert!(!unverified_platform_allowed(Some("true")));
        assert!(!unverified_platform_allowed(None));
    }

    #[test]
    fn the_ctrl_alt_shift_s_combo_fires_only_on_a_fresh_s_press() {
        let (mask, fired) = hotkey_press(0, HOTKEY_VK_CONTROL, true);
        assert_eq!((mask, fired), (0b0010, false));
        let (mask, fired) = hotkey_press(mask, HOTKEY_VK_ALT, true);
        assert_eq!((mask, fired), (0b0110, false));
        let (mask, fired) = hotkey_press(mask, HOTKEY_VK_SHIFT, true);
        assert_eq!((mask, fired), (0b0111, false));
        let (mask, fired) = hotkey_press(mask, HOTKEY_VK_S, true);
        assert_eq!((mask, fired), (0b1111, true));
        // Holding S repeats its down: never a second stop.
        let (mask, fired) = hotkey_press(mask, HOTKEY_VK_S, true);
        assert_eq!((mask, fired), (0b1111, false));
        let (mask, _) = hotkey_press(mask, HOTKEY_VK_S, false);
        let (mask, fired) = hotkey_press(mask, HOTKEY_VK_S, true);
        assert_eq!((mask, fired), (0b1111, true));
        // The hook may name the right-hand keys themselves.
        assert!(is_shift_key(HOTKEY_VK_RSHIFT));
        let (right, fired) = hotkey_press(0, HOTKEY_VK_RSHIFT, true);
        assert_eq!((right, fired), (0b0001, false));
    }

    #[test]
    fn a_webview_child_belongs_to_the_app_through_its_root_and_owner() {
        let ours = 42;
        // The leaf is msedgewebview2.exe; the root is ours.
        assert!(root_belongs_to_app(Some(7), Some(ours), None, ours, &[]));
        // An owned popup: the leaf and root may differ, the owner is ours.
        assert!(root_belongs_to_app(Some(7), Some(8), Some(ours), ours, &[]));
        // The leaf alone is never enough.
        assert!(!root_belongs_to_app(Some(7), Some(8), Some(9), ours, &[]));
        assert!(!root_belongs_to_app(None, None, None, ours, &[]));
        // An unowned WebView2 popup belongs to the browser process.
        assert!(root_belongs_to_app(Some(7), Some(7), None, ours, &[7, 8]));
    }

    #[test]
    fn tagged_events_over_ours_or_elevated_are_swallowed() {
        assert!(swallow_tagged(true, true, false));
        assert!(swallow_tagged(true, false, true));
        assert!(!swallow_tagged(true, false, false));
        assert!(!swallow_tagged(false, true, true));
    }

    #[test]
    fn a_point_is_inside_only_the_window_that_contains_it() {
        assert!(point_in_bounds(5.0, 6.0, 0.0, 0.0, 10.0, 10.0));
        assert!(point_in_bounds(0.0, 0.0, 0.0, 0.0, 10.0, 10.0));
        assert!(!point_in_bounds(10.0, 6.0, 0.0, 0.0, 10.0, 10.0));
        assert!(!point_in_bounds(-1.0, 6.0, 0.0, 0.0, 10.0, 10.0));
        assert!(!point_in_bounds(5.0, 10.0, 0.0, 0.0, 10.0, 10.0));
    }

    #[test]
    fn own_floating_overlays_are_skipped_but_the_main_window_is_not() {
        register_overlay_window_number(9_001);
        register_overlay_window_number(9_002);
        assert!(is_overlay_window_number(9_001));
        assert!(is_overlay_window_number(9_002));
        assert!(!is_overlay_window_number(9_003));
        unregister_overlay_window_number(9_001);
        assert!(!is_overlay_window_number(9_001));
        assert!(x11_overlay_window(true, true));
        assert!(!x11_overlay_window(true, false));
        assert!(!x11_overlay_window(false, true));
    }

    #[test]
    fn an_unreadable_process_is_elevated() {
        assert!(elevation_from_query(false, false));
        assert!(elevation_from_query(true, true));
        assert!(!elevation_from_query(true, false));
    }

    #[test]
    fn an_elevated_yappers_refuses_control() {
        assert_eq!(
            windows_availability(true),
            hub_app::ControlAvailability::Elevated
        );
        assert_eq!(
            windows_availability(false),
            hub_app::ControlAvailability::Ready
        );
    }
}
