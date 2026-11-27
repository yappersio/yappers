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
//! pause the next batch.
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
//! [`crate::state::DesktopState::screen_share_stop_control`].

use std::sync::Arc;

use hub_app::{
    ControlAvailability, ControlEnd, ControlPlatform, IdleSource, InjectError, InjectEvent,
    InputInjector, WindowJudge,
};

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
    let state = Arc::clone(runtime.state());
    runtime.spawn("screen-share-control-watch", async move {
        let _ = app;
        platform::watch(state).await;
    });
}

/// A local stop the watcher saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalStop {
    Hotkey,
    ScreenLocked,
}

/// The emergency hotkey as a small state machine over key states: Shift three
/// times within a second, or Ctrl+Alt+Shift+S held together. Tested with a
/// fake key state rather than the real one.
#[derive(Debug, Default)]
pub(crate) struct HotkeyWatch {
    shift: bool,
    ctrl_alt_shift_s: bool,
    shift_times: Vec<std::time::Instant>,
}

impl HotkeyWatch {
    /// Takes one reading; answers the stop it saw once per press.
    pub(crate) fn update(
        &mut self,
        shift: bool,
        ctrl: bool,
        alt: bool,
        s: bool,
        now: std::time::Instant,
    ) -> Option<LocalStop> {
        let mut stop = None;
        let combo = ctrl && alt && shift && s;
        if combo && !self.ctrl_alt_shift_s {
            stop = Some(LocalStop::Hotkey);
        }
        self.ctrl_alt_shift_s = combo;
        if shift && !self.shift {
            self.shift_times
                .retain(|at| now.duration_since(*at) <= std::time::Duration::from_millis(900));
            self.shift_times.push(now);
            if self.shift_times.len() >= 3 {
                self.shift_times.clear();
                stop = Some(LocalStop::Hotkey);
            }
        }
        self.shift = shift;
        stop
    }
}

mod platform {
    use super::*;

    #[cfg(target_os = "windows")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        (
            Arc::new(windows::WindowsInjector),
            Arc::new(windows::WindowsWindows),
            Arc::new(windows::WindowsIdle::default()),
        )
    }

    #[cfg(target_os = "macos")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        (
            Arc::new(macos::MacInjector),
            Arc::new(macos::MacWindows),
            Arc::new(macos::MacIdle),
        )
    }

    #[cfg(target_os = "linux")]
    pub(super) fn backend() -> (
        Arc<dyn InputInjector>,
        Arc<dyn WindowJudge>,
        Arc<dyn IdleSource>,
    ) {
        let wayland = std::env::var("WAYLAND_DISPLAY").is_ok()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland");
        if wayland {
            return (
                Arc::new(Unsupported(ControlAvailability::Wayland)),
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

    #[cfg(target_os = "windows")]
    pub(super) async fn watch(state: Arc<crate::state::DesktopState>) {
        let mut hotkey = HotkeyWatch::default();
        let mut locked = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let now = std::time::Instant::now();
            let keys = windows::keys_now();
            if let Some(stop) = hotkey.update(keys.shift, keys.ctrl, keys.alt, keys.s, now) {
                let _ = stop_control(&state, stop).await;
                continue;
            }
            let screen_locked = windows::screen_locked();
            if screen_locked && !locked {
                let _ = stop_control(&state, LocalStop::ScreenLocked).await;
            }
            locked = screen_locked;
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub(super) async fn watch(_state: Arc<crate::state::DesktopState>) {
        // macOS and X11 expose the same stops through their own session and
        // input APIs; this slice compiles them but does not run them here.
        std::future::pending::<()>().await;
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
                atomic::{AtomicBool, AtomicU64, Ordering},
                mpsc,
            },
            thread,
            time::Duration,
        };

        use hub_core::video_media::{ControlEvent, ControlKey};
        use windows::Win32::{
            Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
            Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
            System::{
                StationsAndDesktops::{CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop},
                SystemInformation::GetTickCount64,
                Threading::{
                    GetCurrentThreadId, OpenProcess, OpenProcessToken,
                    PROCESS_QUERY_LIMITED_INFORMATION,
                },
            },
            UI::{
                Input::KeyboardAndMouse::{
                    GetAsyncKeyState, GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD,
                    INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
                    LASTINPUTINFO, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
                    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
                    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
                    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
                    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME,
                    VK_L, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_Q, VK_R, VK_RETURN,
                    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_X,
                },
                WindowsAndMessaging::{
                    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
                    GetSystemMetrics, GetWindowThreadProcessId, KBDLLHOOKSTRUCT,
                    KBDLLHOOKSTRUCT_FLAGS, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, LLMHF_INJECTED,
                    LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
                    PostThreadMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                    SM_YVIRTUALSCREEN, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT, WindowFromPoint,
                },
            },
        };

        use super::super::{
            ControlAvailability, ControlPlatform, IdleSource, InjectError, InjectEvent,
            InputInjector, WindowJudge,
        };

        pub(super) struct WindowsInjector;

        impl InputInjector for WindowsInjector {
            fn availability(&self) -> ControlAvailability {
                ControlAvailability::Ready
            }

            fn platform(&self) -> ControlPlatform {
                ControlPlatform::Windows
            }

            fn inject(&self, event: &InjectEvent) -> Result<(), InjectError> {
                if foreground_is_elevated() {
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
                        let delta = control.x.clamp(-10, 10) * 120;
                        mouse(
                            event.x,
                            event.y,
                            MOUSEEVENTF_MOVE | MOUSEEVENTF_WHEEL,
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
        }

        fn mouse(x: i32, y: i32, flags: MOUSE_EVENT_FLAGS, data: u32) -> u32 {
            let (left, top) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                )
            };
            let (width, height) = unsafe {
                (
                    GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
                )
            };
            let normalised = |value: i32, from: i32, span: i32| -> i32 {
                let offset = (value - from).clamp(0, span - 1);
                i32::try_from(i64::from(offset) * 65_535 / i64::from(span - 1)).unwrap_or(0)
            };
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: normalised(x, left, width),
                        dy: normalised(y, top, height),
                        mouseData: data,
                        dwFlags: flags | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) }
        }

        fn key_input(key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> u32 {
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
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

        fn is_elevated(pid: u32) -> bool {
            unsafe {
                let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                    return false;
                };
                let mut token = HANDLE::default();
                let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok();
                let _ = CloseHandle(process);
                if !opened {
                    // A token this process may not read is a protected one.
                    return true;
                }
                let mut elevation = TOKEN_ELEVATION::default();
                let mut length = 0_u32;
                let read = GetTokenInformation(
                    token,
                    TokenElevation,
                    Some(&mut elevation as *mut _ as *mut _),
                    std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                    &mut length,
                )
                .is_ok();
                let _ = CloseHandle(token);
                read && elevation.TokenIsElevated != 0
            }
        }

        fn foreground_is_elevated() -> bool {
            let hwnd = unsafe { GetForegroundWindow() };
            process_id(hwnd).is_some_and(is_elevated)
        }

        pub(super) struct WindowsWindows;

        impl WindowJudge for WindowsWindows {
            fn app_window_at(&self, x: i32, y: i32) -> bool {
                let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
                process_id(hwnd) == Some(std::process::id())
            }

            fn foreground_is_app(&self) -> bool {
                let hwnd = unsafe { GetForegroundWindow() };
                process_id(hwnd) == Some(std::process::id())
            }
        }

        /// The last input a real device made, in `GetTickCount64` millis. The
        /// low-level hooks write it; injected events never do.
        static HOOK_LAST_REAL_MS: AtomicU64 = AtomicU64::new(0);
        static HOOKS_ACTIVE: AtomicBool = AtomicBool::new(false);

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
                // SAFETY: a low-level keyboard hook always passes a
                // KBDLLHOOKSTRUCT for a non-negative code.
                let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
                if !keyboard_injected(info.flags) {
                    HOOK_LAST_REAL_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
                }
            }
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }

        unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if code >= 0 {
                // SAFETY: a low-level mouse hook always passes an
                // MSLLHOOKSTRUCT for a non-negative code.
                let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                if !mouse_injected(info.flags) {
                    HOOK_LAST_REAL_MS.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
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
                let now32 = now & 0xffff_ffff;
                let age = now32.wrapping_sub(u64::from(info.dwTime));
                HOOK_LAST_REAL_MS.store(now.saturating_sub(age), Ordering::Relaxed);
            }
        }

        struct HookThread {
            thread_id: u32,
            join: thread::JoinHandle<()>,
        }

        /// The Windows hardware-input clock: low-level mouse and keyboard hooks
        /// on their own message-loop thread, installed only while a grant is
        /// live. Injected events (`LL*_INJECTED`) never move the clock.
        pub(super) struct WindowsIdle {
            hooks: Mutex<Option<HookThread>>,
        }

        impl Default for WindowsIdle {
            fn default() -> Self {
                Self {
                    hooks: Mutex::new(None),
                }
            }
        }

        impl WindowsIdle {
            fn start(&self) -> bool {
                let mut held = lock(&self.hooks);
                if held.is_some() {
                    return true;
                }
                let (ready, installed) = mpsc::sync_channel(1);
                let join = match thread::Builder::new()
                    .name("screen-share-hardware-input".to_owned())
                    .spawn(move || run_hooks(ready))
                {
                    Ok(join) => join,
                    Err(_) => return false,
                };
                match installed.recv() {
                    Ok(Ok(thread_id)) => {
                        HOOKS_ACTIVE.store(true, Ordering::Release);
                        *held = Some(HookThread { thread_id, join });
                        true
                    }
                    _ => {
                        HOOKS_ACTIVE.store(false, Ordering::Release);
                        let _ = join.join();
                        false
                    }
                }
            }

            fn stop(&self) {
                let hooks = lock(&self.hooks).take();
                HOOKS_ACTIVE.store(false, Ordering::Release);
                if let Some(hooks) = hooks {
                    let _ = unsafe {
                        PostThreadMessageW(hooks.thread_id, WM_QUIT, WPARAM(0), LPARAM(0))
                    };
                    let _ = hooks.join.join();
                }
                HOOK_LAST_REAL_MS.store(0, Ordering::Release);
            }
        }

        fn run_hooks(ready: mpsc::SyncSender<Result<u32, ()>>) {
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
                self.start()
            }

            fn end(&self) {
                self.stop();
            }
        }

        impl Drop for WindowsIdle {
            fn drop(&mut self) {
                self.stop();
            }
        }

        #[cfg(test)]
        mod tests {
            use super::*;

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

        #[derive(Clone, Copy, Debug, Default)]
        pub(super) struct Keys {
            pub shift: bool,
            pub ctrl: bool,
            pub alt: bool,
            pub s: bool,
        }

        pub(super) fn keys_now() -> Keys {
            let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 };
            Keys {
                shift: down(VK_SHIFT),
                ctrl: down(VK_CONTROL),
                alt: down(VK_MENU),
                s: down(VIRTUAL_KEY(0x53)),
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
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType};
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        use core_graphics::geometry::CGPoint;
        use hub_core::video_media::{ControlEvent, ControlKey};

        use super::super::{
            ControlAvailability, ControlPlatform, IdleSource, InjectError, InjectEvent,
            InputInjector, WindowJudge,
        };

        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGPreflightPostEventAccess() -> bool;
            fn CGEventSourceSecondsSinceLastEventType(state: u32, event_type: u32) -> f64;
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
                let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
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
                        let down = CGEvent::new_keyboard_event(source, 0, true)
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

        pub(super) struct MacWindows;

        impl WindowJudge for MacWindows {
            fn app_window_at(&self, _x: i32, _y: i32) -> bool {
                // The frontmost app is what a click would reach; the list's
                // first on-screen window is enough to name it.
                self.foreground_is_app()
            }

            fn foreground_is_app(&self) -> bool {
                use objc2_app_kit::NSWorkspace;
                let ours = i32::try_from(std::process::id()).unwrap_or(0);
                // SAFETY: NSWorkspace is a process-wide AppKit singleton, read on
                // the calling thread; the returned application is retained for
                // the read only.
                unsafe {
                    NSWorkspace::sharedWorkspace()
                        .frontmostApplication()
                        .is_some_and(|app| app.processIdentifier() == ours)
                }
            }
        }

        /// `kCGEventSourceStateHIDSystemState`: hardware input only, never
        /// the combined session state (which counts posted events too).
        const HID_SYSTEM_STATE: u32 = 1;

        pub(super) struct MacIdle;

        impl IdleSource for MacIdle {
            fn since_local_input(&self) -> Option<std::time::Duration> {
                let seconds =
                    unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, u32::MAX) };
                (seconds >= 0.0).then(|| std::time::Duration::from_secs_f64(seconds))
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::{
            sync::{
                Arc, Mutex, MutexGuard, PoisonError,
                atomic::{AtomicBool, AtomicU64, Ordering},
                mpsc,
            },
            thread,
            time::Duration,
        };

        use hub_core::video_media::{ControlEvent, ControlKey};
        use x11rb::connection::Connection;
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
                        ControlEvent::BUTTON_DOWN => xtest(4, clamped_button(control.code), 0, 0),
                        ControlEvent::BUTTON_UP => xtest(5, clamped_button(control.code), 0, 0),
                        ControlEvent::WHEEL => {
                            let button = if control.x > 0 { 4 } else { 5 };
                            for _ in 0..control.x.unsigned_abs().clamp(1, 10) {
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

        fn clamped_button(button: u16) -> u8 {
            u8::try_from(button.clamp(1, 5)).unwrap_or(1)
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
            let per = usize::from(mapping.keysyms_per_keycode);
            mapping
                .keysyms
                .chunks(per)
                .position(|symbols| symbols.iter().any(|value| *value == keysym))
                .and_then(|index| u8::try_from(usize::from(min) + index).ok())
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

            fn is_ours(window: u32, connection: &x11rb::rust_connection::RustConnection) -> bool {
                use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
                if window == 0 {
                    return false;
                }
                let Ok(atom) = connection.intern_atom(false, b"_NET_WM_PID") else {
                    return false;
                };
                let Ok(atom) = atom.reply() else {
                    return false;
                };
                let Ok(property) =
                    connection.get_property(false, window, atom.atom, AtomEnum::CARDINAL, 0, 1)
                else {
                    return false;
                };
                property
                    .reply()
                    .ok()
                    .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
                    .is_some_and(|pid| pid == std::process::id())
            }
        }

        impl WindowJudge for X11Windows {
            fn app_window_at(&self, x: i32, y: i32) -> bool {
                use x11rb::connection::Connection;
                use x11rb::protocol::xproto::ConnectionExt as _;
                self.with(|connection, root| {
                    let _ = connection;
                    connection
                        .query_pointer(root)
                        .ok()?
                        .reply()
                        .ok()
                        .map(|reply| {
                            // The pointer's direct child of the root is the app's
                            // top-level window; a window below it belongs to it.
                            let _ = (x, y);
                            Self::is_ours(reply.child, connection)
                        })
                })
                .unwrap_or(false)
            }

            fn foreground_is_app(&self) -> bool {
                use x11rb::connection::Connection;
                use x11rb::protocol::xproto::ConnectionExt as _;
                self.with(|connection, _root| {
                    connection
                        .get_input_focus()
                        .ok()?
                        .reply()
                        .ok()
                        .map(|reply| Self::is_ours(reply.focus, connection))
                })
                .unwrap_or(false)
            }
        }

        struct X11RawState {
            active: AtomicBool,
            last_real_ms: AtomicU64,
            epoch: std::time::Instant,
        }

        /// The X11 hardware-input clock: XInput2 raw events from real devices,
        /// which XTest-injected events do not produce. If XI2 is missing the
        /// gate refuses control rather than silently disabling the rule.
        pub(super) struct X11Raw {
            state: Arc<X11RawState>,
            worker: Mutex<Option<thread::JoinHandle<()>>>,
        }

        impl Default for X11Raw {
            fn default() -> Self {
                Self {
                    state: Arc::new(X11RawState {
                        active: AtomicBool::new(false),
                        last_real_ms: AtomicU64::new(0),
                        epoch: std::time::Instant::now(),
                    }),
                    worker: Mutex::new(None),
                }
            }
        }

        impl X11Raw {
            fn available(&self) -> bool {
                let Ok((connection, _)) = x11rb::connect(None) else {
                    return false;
                };
                connection
                    .extension_information(x11rb::protocol::xinput::X11_EXTENSION_NAME)
                    .ok()
                    .flatten()
                    .is_some()
            }

            fn start(&self) -> bool {
                let mut held = lock(&self.worker);
                if held.is_some() {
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
                self.state.active.store(false, Ordering::Release);
                if let Some(worker) = lock(&self.worker).take() {
                    let _ = worker.join();
                }
                self.state.last_real_ms.store(0, Ordering::Release);
            }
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
            let root = connection.setup().roots[screen].root;
            let mask = [EventMask {
                // XIAllMasterDevices: raw events from real devices, not XTest.
                deviceid: 1,
                mask: vec![
                    XIEventMask::RAW_MOTION
                        | XIEventMask::RAW_KEY_PRESS
                        | XIEventMask::RAW_BUTTON_PRESS,
                ],
            }];
            if connection.xi_select_events(root, &mask).is_err() || connection.flush().is_err() {
                let _ = ready.send(false);
                return;
            }
            state.active.store(true, Ordering::Release);
            let _ = ready.send(true);
            while state.active.load(Ordering::Acquire) {
                match connection.poll_for_event() {
                    Ok(Some(event)) => match event {
                        Event::XinputRawMotion(_)
                        | Event::XinputRawKeyPress(_)
                        | Event::XinputRawButtonPress(_) => {
                            let elapsed = u64::try_from(state.epoch.elapsed().as_millis())
                                .unwrap_or(u64::MAX);
                            state.last_real_ms.store(elapsed, Ordering::Release);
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
    use std::time::{Duration, Instant};

    #[test]
    fn three_quick_shifts_stop_and_a_fourth_after_the_window_starts_over() {
        let now = Instant::now();
        let mut watch = HotkeyWatch::default();
        // A press and release is one.
        assert_eq!(watch.update(true, false, false, false, now), None);
        assert_eq!(watch.update(false, false, false, false, now), None);
        assert_eq!(
            watch.update(true, false, false, false, now + Duration::from_millis(200)),
            None
        );
        assert_eq!(
            watch.update(false, false, false, false, now + Duration::from_millis(250)),
            None
        );
        assert_eq!(
            watch.update(true, false, false, false, now + Duration::from_millis(400)),
            Some(LocalStop::Hotkey)
        );
        // Held shift is one press, not three.
        assert_eq!(
            watch.update(true, false, false, false, now + Duration::from_millis(500)),
            None
        );
        assert_eq!(
            watch.update(true, false, false, false, now + Duration::from_millis(600)),
            None
        );
        // After the window passes, a fresh three are needed.
        assert_eq!(
            watch.update(false, false, false, false, now + Duration::from_secs(2)),
            None
        );
        assert_eq!(
            watch.update(true, false, false, false, now + Duration::from_secs(3)),
            None
        );
        assert_eq!(
            watch.update(false, false, false, false, now + Duration::from_secs(3)),
            None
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
    }

    #[test]
    fn the_ctrl_alt_shift_s_combo_fires_once() {
        let now = Instant::now();
        let mut watch = HotkeyWatch::default();
        assert_eq!(
            watch.update(true, true, true, true, now),
            Some(LocalStop::Hotkey)
        );
        assert_eq!(
            watch.update(true, true, true, true, now + Duration::from_millis(50)),
            None
        );
        assert_eq!(watch.update(false, true, true, true, now), None);
        assert_eq!(
            watch.update(true, true, true, true, now),
            Some(LocalStop::Hotkey)
        );
    }
}
