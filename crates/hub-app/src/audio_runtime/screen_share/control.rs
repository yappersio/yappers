//! Remote control during a screen share: a viewer asks to control the
//! sharer's mouse and keyboard, the sharer allows or declines, and the
//! controller's input is injected on this device (`docs/design/remote-control.md`).
//!
//! ## The grant
//!
//! Only a monitor share takes control. A viewer sends one `ControlRequest`;
//! the sharer's application shows it, naming the caller as the verified link
//! does, and answers with [`ControlBoard::answer`]. One grant at a time: a new
//! grant ends the previous one. A grant is per peer, per share generation,
//! held in memory only; it ends with a revoke, a release, the controller's
//! link closing, the share ending, the app lock, a screen lock, ten minutes
//! without remote input, or a sustained flood.
//!
//! ## Input batches
//!
//! The controller sends [`ControlInput`] batches on its own direct link; the
//! sharer takes one only from the granted peer, for the granted generation,
//! with a sequence above the last. Pointer moves are coalesced to the newest
//! within [`hub_core::limits::CONTROL_MOVES_PER_SECOND`]; buttons and keys,
//! text and batch events have their own limits. Excess is dropped, and a
//! sustained flood ends the grant.
//!
//! ## Injection
//!
//! [`RemoteControl`] is the guard between an accepted batch and the
//! operating system. Every event passes the same checks in order: the
//! sharer's own input wins for a second, a Yappers window under the pointer
//! ignores the pointer and one in front ignores keys, text and the wheel, a blocked OS shortcut is dropped unless the
//! grant allows system shortcuts, and the point is clamped to the captured
//! monitor. Held keys and buttons are tracked and released on every stop
//! path, and [`RemoteControl`]'s `Drop` releases them too.
//!
//! The platform pieces are traits ([`InputInjector`], [`WindowJudge`],
//! [`IdleSource`]) so every rule is tested with fakes; the desktop supplies
//! the real operating-system implementations.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    limits::{
        CONTROL_ACTIONS_PER_SECOND, CONTROL_ASK_AGAIN_MS, CONTROL_BATCH_MAX_EVENTS,
        CONTROL_IDLE_END_MS, CONTROL_MOVES_PER_SECOND, CONTROL_REQUEST_EXPIRY_MS,
        CONTROL_TEXT_MAX_CHARS,
    },
    video_media::{
        ControlEvent, ControlInput, ControlInputExtensions, ControlKey, ControlPermission,
        ControlPermissionExtensions, StreamControl, StreamPeer, TrackKind,
    },
};
use tokio::time::Instant;

use super::{ScreenShareError, hub::ShareHub};

/// How long a control request waits for the sharer's answer.
pub(super) const REQUEST_EXPIRY: Duration = Duration::from_millis(CONTROL_REQUEST_EXPIRY_MS);
/// How long a controller waits after a no before it may ask again.
pub(super) const ASK_AGAIN_AFTER: Duration = Duration::from_millis(CONTROL_ASK_AGAIN_MS);
/// Ten minutes without remote input ends control.
pub(super) const IDLE_END: Duration = Duration::from_millis(CONTROL_IDLE_END_MS);
/// How long after the sharer's own input remote input is ignored.
pub(super) const LOCAL_INPUT_WINS: Duration = Duration::from_secs(1);
/// How long a controller waits for any answer before it stops waiting: a
/// little longer than the sharer's own expiry, so an older sharer that does
/// not know control never leaves the button waiting.
pub(super) const ASK_WAIT: Duration = Duration::from_secs(35);
/// A window of dropped events that counts as a flood strike.
const FLOOD_DROPS: u16 = 60;
/// This many sustained flood windows end the grant.
const FLOOD_STRIKES: u8 = 3;
/// The one-second window the limits and flood strikes count in.
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// What a viewer hears about its own request to control, or about who
/// controls the screen it watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStatus {
    /// This monitor share can be controlled; no one controls it now.
    Available,
    /// This share cannot be controlled here.
    Unavailable,
    /// This viewer controls: its input goes to the sharer.
    Granted {
        allow_shortcuts: bool,
    },
    Declined,
    /// The sharer took control back, the controller released it, or it ended
    /// on its own.
    Revoked,
    Expired,
    /// Any watcher's view of who controls now, or `None`.
    Activity {
        controller: Option<StreamPeer>,
    },
}

/// A remote event the sharer's machine refused, told once so the sharer
/// knows control is not reaching that surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlBlocked {
    /// The target runs elevated; UIPI cannot be bypassed.
    Elevated,
    /// A click or a key met a Yappers window, which never takes remote input.
    AppWindow,
}

/// Why control ended, for the sharer's notice after it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlEnd {
    /// The controller gave control back.
    Released,
    /// The sharer stopped it from the pill or the viewers list.
    Revoked,
    /// The controller's link closed or it left the share.
    ControllerLeft,
    /// Ten minutes passed without remote input.
    Idle,
    /// The controller flooded the sharer.
    Flood,
    /// The app locked.
    AppLocked,
    /// A chat lock engaged.
    ChatLocked,
    /// The operating system locked or switched session.
    ScreenLocked,
    /// The share ended.
    ShareEnded,
    /// Another viewer was granted control.
    Replaced,
    /// The emergency hotkey stopped it.
    Hotkey,
    /// The platform's input hooks stopped reporting while input went on.
    HookLost,
}

/// Who asks to control this device's screen and who controls it now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub requests: Vec<StreamPeer>,
    pub controller: Option<StreamPeer>,
    pub allow_shortcuts: bool,
    /// The current grant's identity, for the permission every watcher gets.
    pub grant_id: Option<u64>,
}

/// Whether this device can inject input at all, and if not, what the sharer
/// must do or why it cannot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlAvailability {
    Ready,
    /// macOS: the app needs Accessibility permission.
    Accessibility,
    /// Wayland without a remote-desktop portal crate.
    Wayland,
    /// This platform is not verified for remote control yet.
    Unverified,
    /// Yappers itself runs elevated; it refuses to inject into the desktop.
    Elevated,
    /// No monitor share, no injection backend, or a mobile build.
    Unsupported,
}

/// A monitor's real bounds in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// The platform a grant injects into, for the shortcut policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlPlatform {
    Windows,
    MacOs,
    Linux,
    Other,
}

/// One event as the injector sees it, its point already clamped to the
/// monitor and absolute in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectEvent {
    pub event: ControlEvent,
    /// Absolute screen pixels for a pointer event; 0 otherwise.
    pub x: i32,
    pub y: i32,
}

/// Why an injected event did not reach the operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectError {
    /// The foreground window runs elevated; UIPI would block it. Never
    /// bypassed.
    Elevated,
    /// The platform refused the injection.
    Failed,
    /// No backend is available here.
    Unavailable,
}

/// The operating system's input injection.
pub trait InputInjector: Send + Sync {
    fn availability(&self) -> ControlAvailability;
    fn platform(&self) -> ControlPlatform;
    fn inject(&self, event: &InjectEvent) -> Result<(), InjectError>;

    /// Sends an up for held input. Ups are harmless, so a platform need not
    /// repeat its elevation precheck: a stop path works while an admin window
    /// is in front. The default is the ordinary injection.
    fn release(&self, event: &InjectEvent) -> Result<(), InjectError> {
        self.inject(event)
    }
}

/// Which windows belong to Yappers, so the controller can never act on the
/// app itself.
pub trait WindowJudge: Send + Sync {
    /// Whether the window at this absolute point is Yappers's.
    fn app_window_at(&self, x: i32, y: i32) -> bool;
    /// Whether the foreground window is Yappers's.
    fn foreground_is_app(&self) -> bool;
    /// Whether the foreground window lies on `monitor`, the shared one: keys
    /// and text reach the focused window, so they go only to one the
    /// controller can see. A platform that cannot tell answers `false`, so
    /// it injects no key or text: fail closed.
    fn foreground_on_monitor(&self, monitor: MonitorRect) -> bool {
        let _ = monitor;
        false
    }
    /// Whether the window at this absolute point is the shell's taskbar or
    /// Start window, refused a click while shortcuts are off. A platform that
    /// cannot tell reliably answers `false`.
    fn shell_window_at(&self, x: i32, y: i32) -> bool {
        let _ = (x, y);
        false
    }
}

/// How long since the sharer's own, non-injected input: the local-input-wins
/// clock.
pub trait IdleSource: Send + Sync {
    /// How long since the sharer's own hardware input: injected events never
    /// count. `None` when the platform has seen no local input since it began
    /// watching, which never blocks remote input.
    fn since_local_input(&self) -> Option<Duration>;

    /// Start watching hardware input while a grant is live; `false` when the
    /// platform has no reliable hardware-only source, so the grant is refused.
    fn begin(&self) -> bool {
        true
    }

    /// Stop watching: every stop path calls this.
    fn end(&self) {}

    /// A wake when the platform saw real input while a grant is live, so the
    /// hub can release held input at once rather than on the next batch.
    fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}

/// What one injected batch did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InjectReport {
    /// Events actually handed to the platform.
    pub injected: usize,
    /// The sharer was using the device: every event was ignored.
    pub local_input: bool,
    /// A Yappers window was under the pointer, or in front of a key, text or wheel event.
    pub app_window: bool,
    /// A key or text event found the focused window off the shared monitor:
    /// the batch stopped and held input was released.
    pub off_monitor: bool,
    /// A click on the shell's taskbar or Start window was dropped while
    /// shortcuts are off.
    pub shell_window: bool,
    /// A blocked OS shortcut was dropped.
    pub blocked_shortcut: bool,
    /// The target runs elevated; nothing more was injected.
    pub elevated: bool,
    /// The platform refused an event.
    pub failed: bool,
}

/// The guard between accepted input and the operating system (see the
/// module doc). Shared by the hub and the desktop.
pub struct RemoteControl {
    injector: Arc<dyn InputInjector>,
    windows: Arc<dyn WindowJudge>,
    idle: Arc<dyn IdleSource>,
    monitor: Mutex<Option<MonitorRect>>,
    held: Mutex<HeldInput>,
    /// Where the pointer last went, for a wheel's window check and released
    /// buttons; a wheel's tick count is never a position.
    last_pointer: Mutex<Option<(i32, i32)>>,
    /// One mutation at a time: an injection and a stop path's release never
    /// interleave their events.
    gate: Mutex<()>,
    /// How many grants hold the clock; a stop without a grant never ends
    /// another share's clock.
    grants: std::sync::atomic::AtomicUsize,
    /// Whether any share here has a pending control request or a live controller.
    control_session: tokio::sync::watch::Sender<bool>,
}

impl std::fmt::Debug for RemoteControl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteControl")
            .field("availability", &self.availability())
            .field("monitor", &self.monitor())
            .finish_non_exhaustive()
    }
}

impl RemoteControl {
    pub fn new(
        injector: Arc<dyn InputInjector>,
        windows: Arc<dyn WindowJudge>,
        idle: Arc<dyn IdleSource>,
    ) -> Self {
        Self {
            injector,
            windows,
            idle,
            monitor: Mutex::new(None),
            held: Mutex::new(HeldInput::default()),
            last_pointer: Mutex::new(None),
            gate: Mutex::new(()),
            grants: std::sync::atomic::AtomicUsize::new(0),
            control_session: tokio::sync::watch::channel(false).0,
        }
    }

    /// A device with no injection backend: mobile, and tests that do not
    /// exercise control.
    #[must_use]
    pub fn unsupported() -> Self {
        Self::new(
            Arc::new(UnsupportedInjector),
            Arc::new(NoWindows),
            Arc::new(NoIdle),
        )
    }

    #[must_use]
    pub fn availability(&self) -> ControlAvailability {
        self.injector.availability()
    }

    /// The captured monitor, `None` while this device shares no monitor.
    #[must_use]
    pub fn monitor(&self) -> Option<MonitorRect> {
        *lock(&self.monitor)
    }

    /// Whether a control request waits or a controller holds this device's screen now.
    #[must_use]
    pub fn control_session_active(&self) -> bool {
        *self.control_session.borrow()
    }

    /// Notifies when a control request starts or ends and when control starts or ends.
    #[must_use]
    pub fn watch_control_session(&self) -> tokio::sync::watch::Receiver<bool> {
        self.control_session.subscribe()
    }

    pub(super) fn set_control_session(&self, active: bool) {
        self.control_session.send_if_modified(|held| {
            if *held == active {
                false
            } else {
                *held = active;
                true
            }
        });
    }

    /// The capture now shares `monitor`; `None` ends control and forgets the
    /// bounds.
    pub fn set_monitor(&self, monitor: Option<MonitorRect>) {
        if *lock(&self.monitor) != monitor {
            let _gate = lock(&self.gate);
            self.release_all_locked();
            *lock(&self.monitor) = monitor;
            *lock(&self.last_pointer) = None;
        }
    }

    /// Whether this device could take control of the current share, once
    /// any missing platform permission is given.
    #[must_use]
    pub fn controllable(&self) -> bool {
        self.monitor().is_some()
            && !matches!(
                self.availability(),
                ControlAvailability::Unsupported
                    | ControlAvailability::Wayland
                    | ControlAvailability::Unverified
                    | ControlAvailability::Elevated
            )
    }

    /// Injects one accepted batch (see the module doc).
    pub fn inject(&self, events: &[ControlEvent], allow_shortcuts: bool) -> InjectReport {
        let _gate = lock(&self.gate);
        self.inject_locked(events, allow_shortcuts)
    }

    fn inject_locked(&self, events: &[ControlEvent], allow_shortcuts: bool) -> InjectReport {
        let mut report = InjectReport::default();
        let Some(monitor) = self.monitor() else {
            return report;
        };
        if self.availability() != ControlAvailability::Ready {
            report.failed = true;
            return report;
        }
        let platform = self.injector.platform();
        let mut clicked = false;
        for event in events {
            if matches!(
                event.kind,
                ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP
            ) && !(1..=3).contains(&event.code)
            {
                // Only left, right and middle exist; another code is never
                // injected nor held.
                continue;
            }
            let (is_held_up, blocked_up, held_modifiers) = {
                let held = lock(&self.held);
                (
                    held.is_held_up(event),
                    held.is_blocked_up(event),
                    held.modifiers(),
                )
            };
            if blocked_up {
                // A blocked modifier's up was never injected: drop it and
                // its modifier bit, so no lone up reaches the system.
                lock(&self.held).clear_blocked(event.code);
                continue;
            }
            if clicked && !is_held_up {
                continue;
            }
            if !is_held_up {
                if self
                    .idle
                    .since_local_input()
                    .is_some_and(|idle| idle < LOCAL_INPUT_WINS)
                {
                    report.local_input = true;
                    self.release_all_locked();
                    return report;
                }
                // What goes to the focused window never goes to Yappers. The pointer is judged
                // by the window under it instead (below): Yappers is in front the moment the
                // sharer pressed Allow, and a click on another window is what brings that
                // one forward.
                if matches!(
                    event.kind,
                    ControlEvent::KEY_DOWN
                        | ControlEvent::KEY_UP
                        | ControlEvent::TEXT
                        | ControlEvent::WHEEL
                ) && self.windows.foreground_is_app()
                {
                    report.app_window = true;
                    self.release_all_locked();
                    return report;
                }
            }
            let moves = matches!(
                event.kind,
                ControlEvent::MOVE | ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP
            );
            let wheel = event.kind == ControlEvent::WHEEL;
            let mut point = if moves {
                clamp_to_monitor(event.x, event.y, monitor)
            } else if wheel {
                self.last_point(monitor)
            } else {
                (0, 0)
            };
            if !is_held_up && (moves || wheel) && self.windows.app_window_at(point.0, point.1) {
                report.app_window = true;
                self.release_all_locked();
                return report;
            }
            // Keys and text go to the focused window: only one on the shared
            // monitor, which the controller sees, ever takes them.
            if !is_held_up
                && matches!(
                    event.kind,
                    ControlEvent::KEY_DOWN | ControlEvent::KEY_UP | ControlEvent::TEXT
                )
                && !self.windows.foreground_on_monitor(monitor)
            {
                report.off_monitor = true;
                self.release_all_locked();
                return report;
            }
            if !is_held_up
                && !allow_shortcuts
                && event.kind == ControlEvent::BUTTON_DOWN
                && self.windows.shell_window_at(point.0, point.1)
            {
                report.shell_window = true;
                break;
            }
            if is_held_up && event.kind == ControlEvent::BUTTON_UP {
                // Never release a drag over Yappers: the last point that
                // passed the window check is outside it.
                if self.windows.app_window_at(point.0, point.1) {
                    point = self.last_point(monitor);
                    if self.windows.app_window_at(point.0, point.1) {
                        // Even the remembered point is covered now: Escape
                        // first cancels the drag, then the up is harmless.
                        let empty = BoundedString::new(String::new()).expect("empty control text");
                        for kind in [ControlEvent::KEY_DOWN, ControlEvent::KEY_UP] {
                            let _ = self.injector.release(&InjectEvent {
                                event: ControlEvent {
                                    kind,
                                    modifiers: 0,
                                    x: 0,
                                    y: 0,
                                    code: ControlKey::ESCAPE.0,
                                    text: empty.clone(),
                                },
                                x: 0,
                                y: 0,
                            });
                        }
                    }
                }
            }
            if !is_held_up && blocked_shortcut(platform, event, held_modifiers, allow_shortcuts) {
                report.blocked_shortcut = true;
                // Keep a blocked key out of the held set, but remember its
                // modifier bit for the rest of the chord.
                lock(&self.held).track_blocked(event);
                if matches!(
                    event.kind,
                    ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP
                ) {
                    break;
                }
                continue;
            }
            let inject = InjectEvent {
                event: event.clone(),
                x: point.0,
                y: point.1,
            };
            // A held up always uses the release path: its tag is never
            // swallowed, so the key or button cannot stay down in the OS.
            let result = if is_held_up {
                self.injector.release(&inject)
            } else {
                self.injector.inject(&inject)
            };
            match result {
                Ok(()) => {
                    report.injected = report.injected.saturating_add(1);
                    if moves {
                        *lock(&self.last_pointer) = Some(point);
                    }
                    lock(&self.held).track(event);
                    // After a press or a click only the ups of what is held still
                    // go out: a tap's press and release share a batch, and without
                    // its release the button stays down. Anything else would meet a
                    // window the click may just have changed; a controller sends it
                    // in the next batch. The hook swallow remains the real guard;
                    // this cut is defence in depth.
                    clicked |= matches!(
                        event.kind,
                        ControlEvent::BUTTON_DOWN | ControlEvent::BUTTON_UP
                    );
                }
                Err(InjectError::Elevated) => {
                    report.elevated = true;
                    self.release_all_locked();
                    return report;
                }
                Err(InjectError::Failed | InjectError::Unavailable) => {
                    report.failed = true;
                    self.release_all_locked();
                    return report;
                }
            }
        }
        report
    }

    fn last_point(&self, monitor: MonitorRect) -> (i32, i32) {
        let last = *lock(&self.last_pointer);
        last.unwrap_or((
            monitor
                .x
                .saturating_add(i32::try_from(monitor.width / 2).unwrap_or(i32::MAX / 2)),
            monitor
                .y
                .saturating_add(i32::try_from(monitor.height / 2).unwrap_or(i32::MAX / 2)),
        ))
    }

    /// Starts the local-input clock for a new grant. `false` when the platform
    /// cannot tell hardware input from injected input: no grant then.
    pub fn control_started(&self) -> bool {
        use std::sync::atomic::Ordering;
        let held = self.grants.load(Ordering::Acquire);
        if held > 0 {
            self.grants.store(held.saturating_add(1), Ordering::Release);
            return true;
        }
        if self.idle.begin() {
            self.grants.store(1, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Ends the local-input clock on every stop path, then releases held input.
    /// A stop with no grant does not touch another account or share clock.
    pub fn control_ended(&self) {
        use std::sync::atomic::Ordering;
        let held = self.grants.load(Ordering::Acquire);
        if held == 0 {
            return;
        }
        if held > 1 {
            self.grants.store(held - 1, Ordering::Release);
            return;
        }
        self.grants.store(0, Ordering::Release);
        self.idle.end();
        self.release_all();
    }

    /// The platform's real-input wake, while a grant is live.
    #[must_use]
    pub fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.idle.local_input()
    }

    /// Releases every key and button still held by remote input, in an order
    /// that leaves no modifier down: keys, then modifiers, then buttons.
    pub fn release_all(&self) {
        let _gate = lock(&self.gate);
        self.release_all_locked();
    }

    fn release_all_locked(&self) {
        let point = (*lock(&self.last_pointer)).unwrap_or((0, 0));
        let released = lock(&self.held).releases();
        let mut released_all = true;
        for event in released {
            let (x, y) = if event.kind == ControlEvent::BUTTON_UP {
                point
            } else {
                (0, 0)
            };
            let up = InjectEvent {
                event: event.clone(),
                x,
                y,
            };
            // One refused up never stops the rest: each one that went out
            // leaves the held set, and only the refused ones stay for the
            // next stop path to retry.
            if self.injector.release(&up).is_ok() {
                lock(&self.held).track(&event);
            } else {
                released_all = false;
            }
        }
        if released_all {
            lock(&self.held).clear();
        }
    }
}

impl Drop for RemoteControl {
    fn drop(&mut self) {
        self.control_ended();
        self.release_all();
    }
}

/// A monitor's clamped absolute point: `x` and `y` are normalised to
/// 0..=65535 across the monitor, and anything outside it lands on an edge.
#[must_use]
pub fn clamp_to_monitor(x: i32, y: i32, monitor: MonitorRect) -> (i32, i32) {
    let scale = |value: i32, extent: u32| -> i32 {
        let normalised = value.clamp(0, 65_535);
        let offset = i64::from(normalised) * i64::from(extent) / 65_535;
        i32::try_from(offset).unwrap_or(i32::MAX)
    };
    (
        monitor
            .x
            .saturating_add(scale(x, monitor.width.saturating_sub(1))),
        monitor
            .y
            .saturating_add(scale(y, monitor.height.saturating_sub(1))),
    )
}

/// Whether a key event is an OS-level shortcut this grant may not send.
/// `held` is the modifier state the sharer knows its own held keys set; it is
/// ORed with the controller's claimed byte, so separate key-downs that spell
/// a chord cannot slip through with `modifiers = 0`. Ups are never blocked.
/// Ctrl+Alt+Del cannot be injected by any platform; the control dialog says
/// so.
#[must_use]
pub fn blocked_shortcut(
    platform: ControlPlatform,
    event: &ControlEvent,
    held: u8,
    allowed: bool,
) -> bool {
    if allowed || event.kind != ControlEvent::KEY_DOWN {
        return false;
    }
    let modifiers = event.modifiers | held;
    let alt = modifiers & ControlEvent::ALT != 0;
    let control = modifiers & ControlEvent::CONTROL != 0;
    let meta = modifiers & ControlEvent::META != 0;
    let key = ControlKey(event.code);
    match platform {
        ControlPlatform::Windows => {
            // Win+anything and a Win tap; Alt+Tab; Ctrl+Esc (with or without
            // Shift); Alt+Esc and Alt+Shift+Esc, which cycle windows across
            // every monitor.
            meta || key == ControlKey::META
                || (alt && key == ControlKey::TAB)
                || (alt && key == ControlKey::ESCAPE)
                || (control && key == ControlKey::ESCAPE)
        }
        ControlPlatform::MacOs => {
            // Cmd+Space/Tab/Q; Cmd+Option+Esc. Cmd+Q also covers Ctrl+Cmd+Q.
            meta && (key == ControlKey::SPACE
                || key == ControlKey::TAB
                || key == ControlKey::Q
                || (alt && key == ControlKey::ESCAPE))
        }
        // A Super tap opens the desktop's own launcher; Super combinations do
        // the rest.
        ControlPlatform::Linux => meta || key == ControlKey::META,
        ControlPlatform::Other => false,
    }
}

fn permission_ext(grant_id: Option<u64>) -> ControlPermissionExtensions {
    ControlPermissionExtensions {
        grant_id,
        ..ControlPermissionExtensions::default()
    }
}

#[derive(Default)]
struct HeldInput {
    /// Held keys, with the modifier bit they set.
    keys: BTreeMap<u16, u8>,
    buttons: BTreeSet<u16>,
    /// Blocked key-downs, kept only for the modifier mask and their ups.
    blocked: BTreeSet<u16>,
    blocked_modifiers: u8,
}

impl HeldInput {
    /// Whether `event` is the up of something this device injected down.
    fn is_held_up(&self, event: &ControlEvent) -> bool {
        match event.kind {
            ControlEvent::KEY_UP => self.keys.contains_key(&event.code),
            ControlEvent::BUTTON_UP => self.buttons.contains(&event.code),
            _ => false,
        }
    }

    /// Whether `event` is the up of a key-down the shortcut filter blocked.
    fn is_blocked_up(&self, event: &ControlEvent) -> bool {
        event.kind == ControlEvent::KEY_UP && self.blocked.contains(&event.code)
    }

    fn clear_blocked(&mut self, code: u16) {
        if self.blocked.remove(&code) {
            self.blocked_modifiers &= !modifier_bit(code);
        }
    }

    fn track_blocked(&mut self, event: &ControlEvent) {
        if event.kind == ControlEvent::KEY_DOWN {
            self.blocked.insert(event.code);
            self.blocked_modifiers |= modifier_bit(event.code);
        }
    }

    /// The modifier bits the held keys stand for, whichever byte a controller
    /// claims: a META key-down already held makes a later R a Win+R.
    fn modifiers(&self) -> u8 {
        self.keys
            .values()
            .fold(self.blocked_modifiers, |bits, bit| bits | bit)
    }

    fn track(&mut self, event: &ControlEvent) {
        match event.kind {
            ControlEvent::KEY_DOWN => {
                self.keys.insert(event.code, modifier_bit(event.code));
            }
            ControlEvent::KEY_UP => {
                self.keys.remove(&event.code);
            }
            ControlEvent::BUTTON_DOWN => {
                self.buttons.insert(event.code);
            }
            ControlEvent::BUTTON_UP => {
                self.buttons.remove(&event.code);
            }
            _ => {}
        }
    }

    /// The releases for everything still held: keys, then modifiers, then
    /// buttons.
    fn releases(&self) -> Vec<ControlEvent> {
        let mut released = Vec::new();
        let empty = BoundedString::new(String::new()).expect("empty text");
        let mut keys: Vec<u16> = self.keys.keys().copied().collect();
        // Modifiers last, so a key release never turns a held modifier into
        // a shortcut.
        keys.sort_by_key(|code| u8::from(modifier_bit(*code) != 0));
        for code in keys {
            released.push(ControlEvent {
                kind: ControlEvent::KEY_UP,
                modifiers: 0,
                x: 0,
                y: 0,
                code,
                text: empty.clone(),
            });
        }
        for button in &self.buttons {
            released.push(ControlEvent {
                kind: ControlEvent::BUTTON_UP,
                modifiers: 0,
                x: 0,
                y: 0,
                code: *button,
                text: empty.clone(),
            });
        }
        released
    }

    fn clear(&mut self) {
        self.keys.clear();
        self.buttons.clear();
        self.blocked.clear();
        self.blocked_modifiers = 0;
    }
}

const fn modifier_bit(code: u16) -> u8 {
    if code == ControlKey::CONTROL.0 {
        ControlEvent::CONTROL
    } else if code == ControlKey::ALT.0 {
        ControlEvent::ALT
    } else if code == ControlKey::SHIFT.0 {
        ControlEvent::SHIFT
    } else if code == ControlKey::META.0 {
        ControlEvent::META
    } else {
        0
    }
}

/// One viewer, as the sharer's board knows it.
#[derive(Clone, Debug)]
enum Holder {
    Asking {
        since: Instant,
    },
    /// Declined, expired or revoked at `since`: it may ask again after
    /// [`ASK_AGAIN_AFTER`].
    Resting {
        since: Instant,
    },
}

/// The controller's grant, with its replay and rate state.
#[derive(Clone, Debug)]
struct Grant {
    peer: StreamPeer,
    generation: u64,
    /// This grant's identity: every input batch must name it.
    id: u64,
    allow_shortcuts: bool,
    last_sequence: u64,
    last_input: Instant,
    limiter: ControlLimiter,
    /// What the sharer was told this grant does not reach.
    told_blocked: Vec<ControlBlocked>,
    /// Why the last skipped batch was skipped, so the log says each reason once and not
    /// for every pointer move.
    last_skip: Option<InjectReport>,
}

/// The sharer's side of control on one publication.
#[derive(Clone, Debug, Default)]
pub(super) struct ControlBoard {
    viewers: BTreeMap<StreamPeer, Holder>,
    grant: Option<Grant>,
    /// The next grant id, one per answer; never zero.
    next_grant: u64,
    /// The availability the sharer's page last heard from the tick, so a
    /// permission given meanwhile (macOS Accessibility) reaches the page.
    told: Option<ControlAvailability>,
}

/// The answer to a request, and the controller it replaced if any.
pub(super) struct ControlAnswer {
    pub(super) permission: ControlPermission,
    pub(super) ended: Option<StreamPeer>,
}

/// What a batch did on the sharer's side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AcceptedInput {
    /// These events passed the limits and go to the injector.
    Events(Vec<ControlEvent>),
    /// The controller flooded: the grant ends.
    Flood,
}

impl ControlBoard {
    /// `viewer` asks to control. A repeat while asking, or one sooner than
    /// [`ASK_AGAIN_AFTER`] after the last no, is dropped.
    pub(super) fn request(&mut self, viewer: StreamPeer, now: Instant) -> bool {
        if self
            .grant
            .as_ref()
            .is_some_and(|grant| grant.peer == viewer)
        {
            return false;
        }
        match self.viewers.get(&viewer) {
            Some(Holder::Asking { .. }) => false,
            Some(Holder::Resting { since }) if now.duration_since(*since) < ASK_AGAIN_AFTER => {
                false
            }
            _ => {
                self.viewers.insert(viewer, Holder::Asking { since: now });
                true
            }
        }
    }

    /// The sharer answers `viewer`'s waiting request. A grant ends the
    /// controller before it.
    pub(super) fn answer(
        &mut self,
        viewer: StreamPeer,
        allow: bool,
        allow_shortcuts: bool,
        generation: u64,
        now: Instant,
    ) -> Result<ControlAnswer, ScreenShareError> {
        if !matches!(self.viewers.get(&viewer), Some(Holder::Asking { .. })) {
            return Err(ScreenShareError::NoControlRequest);
        }
        if !allow {
            self.viewers.insert(viewer, Holder::Resting { since: now });
            return Ok(ControlAnswer {
                permission: ControlPermission {
                    generation,
                    state: ControlPermission::DECLINED,
                    allow_shortcuts: false,
                    controller: None,
                    ext: ControlPermissionExtensions::default(),
                },
                ended: None,
            });
        }
        let ended = self.grant.take().map(|grant| {
            self.viewers
                .insert(grant.peer, Holder::Resting { since: now });
            grant.peer
        });
        self.next_grant = self.next_grant.wrapping_add(1);
        if self.next_grant == 0 {
            self.next_grant = 1;
        }
        let id = self.next_grant;
        self.grant = Some(Grant {
            peer: viewer,
            generation,
            id,
            allow_shortcuts,
            last_sequence: 0,
            last_input: now,
            limiter: ControlLimiter::default(),
            told_blocked: Vec::new(),
            last_skip: None,
        });
        self.viewers.remove(&viewer);
        Ok(ControlAnswer {
            permission: ControlPermission {
                generation,
                state: ControlPermission::GRANTED,
                allow_shortcuts,
                controller: Some(viewer),
                ext: ControlPermissionExtensions {
                    grant_id: Some(id),
                    ..ControlPermissionExtensions::default()
                },
            },
            ended,
        })
    }

    /// The sharer takes control back from `viewer`.
    pub(super) fn revoke(
        &mut self,
        viewer: StreamPeer,
        now: Instant,
    ) -> Result<(), ScreenShareError> {
        if self.grant.as_ref().is_none_or(|grant| grant.peer != viewer) {
            return Err(ScreenShareError::NotControlling);
        }
        self.grant = None;
        self.viewers.insert(viewer, Holder::Resting { since: now });
        Ok(())
    }

    /// The controller gives control back, or a stop path ends it silently.
    /// A gave-back grant rests nobody: it may ask at once, unlike a no.
    pub(super) fn release(&mut self, viewer: StreamPeer, _now: Instant) -> bool {
        if self.grant.as_ref().is_none_or(|grant| grant.peer != viewer) {
            return false;
        }
        self.grant = None;
        self.viewers.remove(&viewer);
        true
    }

    /// Requests older than [`REQUEST_EXPIRY`] expire; the viewers whose
    /// request did. A rest that is over is forgotten.
    pub(super) fn expire(&mut self, now: Instant) -> Vec<StreamPeer> {
        let mut expired = Vec::new();
        self.viewers.retain(|viewer, holder| match holder {
            Holder::Asking { since } if now.duration_since(*since) >= REQUEST_EXPIRY => {
                expired.push(*viewer);
                *holder = Holder::Resting { since: now };
                true
            }
            Holder::Resting { since } => now.duration_since(*since) < ASK_AGAIN_AFTER,
            _ => true,
        });
        expired
    }

    /// A local stop cancels waiting requests; the viewers whose request did.
    pub(super) fn cancel_requests(&mut self, now: Instant) -> Vec<StreamPeer> {
        let mut cancelled = Vec::new();
        self.viewers.retain(|viewer, holder| match holder {
            Holder::Asking { .. } => {
                cancelled.push(*viewer);
                *holder = Holder::Resting { since: now };
                true
            }
            Holder::Resting { since } => now.duration_since(*since) < ASK_AGAIN_AFTER,
        });
        cancelled
    }

    /// `viewer` left the publication: its request or grant ends with it.
    /// Returns whether this was the controller. Leaving never clears a rest:
    /// a waiting request or a grant rests the viewer like a no, and a rest
    /// already running stays until [`Self::expire`] forgets it, so an
    /// unsubscribe and a new subscribe cannot skip the cooldown.
    pub(super) fn remove(&mut self, viewer: StreamPeer, now: Instant) -> bool {
        let was_controller = self
            .grant
            .as_ref()
            .is_some_and(|grant| grant.peer == viewer);
        if was_controller {
            self.grant = None;
        }
        match self.viewers.get(&viewer) {
            Some(Holder::Resting { .. }) => {}
            Some(Holder::Asking { .. }) => {
                self.viewers.insert(viewer, Holder::Resting { since: now });
            }
            None if was_controller => {
                self.viewers.insert(viewer, Holder::Resting { since: now });
            }
            None => {}
        }
        was_controller
    }

    /// Ten minutes without input end the grant; the peer that held it.
    pub(super) fn idle_ended(&mut self, now: Instant) -> Option<StreamPeer> {
        let peer = self
            .grant
            .as_ref()
            .filter(|grant| now.duration_since(grant.last_input) >= IDLE_END)?;
        let peer = peer.peer;
        self.release(peer, now);
        Some(peer)
    }

    /// One batch from `viewer`'s own link: taken only for the granted peer
    /// and generation, with a sequence above the last.
    pub(super) fn input(
        &mut self,
        viewer: StreamPeer,
        generation: u64,
        grant_id: u64,
        sequence: u64,
        events: &[ControlEvent],
        now: Instant,
    ) -> Option<AcceptedInput> {
        let grant = self.grant.as_mut()?;
        if grant.peer != viewer
            || grant.generation != generation
            || grant.id != grant_id
            || sequence <= grant.last_sequence
        {
            return None;
        }
        grant.last_sequence = sequence;
        let mut admitted = Vec::new();
        let mut dropped = 0_u16;
        for event in events.iter().take(CONTROL_BATCH_MAX_EVENTS) {
            match grant.limiter.admit(event, now) {
                Admit::Yes => admitted.push(event.clone()),
                Admit::Coalesce => {
                    if admitted
                        .last()
                        .is_some_and(|last: &ControlEvent| last.kind == ControlEvent::MOVE)
                    {
                        *admitted.last_mut().expect("a move was admitted") = event.clone();
                    } else {
                        dropped = dropped.saturating_add(1);
                    }
                }
                Admit::Drop => dropped = dropped.saturating_add(1),
            }
        }
        if grant.limiter.flood(now, dropped) {
            let peer = grant.peer;
            self.grant = None;
            self.viewers.insert(peer, Holder::Resting { since: now });
            return Some(AcceptedInput::Flood);
        }
        if admitted.is_empty() {
            return None;
        }
        grant.last_input = now;
        Some(AcceptedInput::Events(admitted))
    }

    /// Tell the sharer once per grant that it does not reach `blocked`, not on
    /// every batch that keeps hitting it.
    pub(super) fn note_blocked(&mut self, viewer: StreamPeer, blocked: ControlBlocked) -> bool {
        let Some(grant) = self.grant.as_mut() else {
            return false;
        };
        if grant.peer != viewer || grant.told_blocked.contains(&blocked) {
            return false;
        }
        grant.told_blocked.push(blocked);
        true
    }

    /// Whether `report`'s reasons differ from those of the grant's last skipped batch.
    pub(super) fn note_skip(&mut self, viewer: StreamPeer, report: InjectReport) -> bool {
        let reasons = InjectReport {
            injected: 0,
            ..report
        };
        self.grant
            .as_mut()
            .filter(|grant| grant.peer == viewer)
            .is_some_and(|grant| grant.last_skip.replace(reasons) != Some(reasons))
    }

    /// The controller's `ControlRelease`: the grant ends.
    pub(super) fn released(&mut self, viewer: StreamPeer, generation: u64, now: Instant) -> bool {
        if !self
            .grant
            .as_ref()
            .is_some_and(|grant| grant.peer == viewer && grant.generation == generation)
        {
            return false;
        }
        self.release(viewer, now)
    }

    pub(super) fn controls(&self) -> Controls {
        let mut requests: Vec<_> = self
            .viewers
            .iter()
            .filter_map(|(viewer, holder)| match holder {
                Holder::Asking { since } => Some((*since, *viewer)),
                _ => None,
            })
            .collect();
        requests.sort();
        Controls {
            requests: requests.into_iter().map(|(_, viewer)| viewer).collect(),
            controller: self.grant.as_ref().map(|grant| grant.peer),
            allow_shortcuts: self
                .grant
                .as_ref()
                .is_some_and(|grant| grant.allow_shortcuts),
            grant_id: self.grant.as_ref().map(|grant| grant.id),
        }
    }
}

enum Admit {
    Yes,
    /// A move over the budget: the newest move replaces the previous one.
    Coalesce,
    Drop,
}

/// The sharer's per-controller rate window and flood strikes.
#[derive(Clone, Debug, Default)]
struct ControlLimiter {
    window_start: Option<Instant>,
    moves: u16,
    actions: u8,
    chars: u16,
    dropped: u16,
    strikes: u8,
    /// This window already counted its flood strike.
    struck: bool,
    /// Keys and buttons this grant sent down: their ups always pass, so a
    /// spent budget never leaves one stuck.
    held_keys: BTreeSet<u16>,
    held_buttons: BTreeSet<u16>,
}

impl ControlLimiter {
    fn admit(&mut self, event: &ControlEvent, now: Instant) -> Admit {
        self.roll(now);
        match event.kind {
            ControlEvent::MOVE => {
                if self.moves >= CONTROL_MOVES_PER_SECOND {
                    Admit::Coalesce
                } else {
                    self.moves += 1;
                    Admit::Yes
                }
            }
            ControlEvent::BUTTON_UP | ControlEvent::KEY_UP => {
                let held = if event.kind == ControlEvent::KEY_UP {
                    self.held_keys.remove(&event.code)
                } else {
                    self.held_buttons.remove(&event.code)
                };
                if held {
                    self.actions = self.actions.saturating_add(1);
                    Admit::Yes
                } else if self.actions >= CONTROL_ACTIONS_PER_SECOND {
                    Admit::Drop
                } else {
                    self.actions += 1;
                    Admit::Yes
                }
            }
            ControlEvent::BUTTON_DOWN | ControlEvent::KEY_DOWN | ControlEvent::WHEEL => {
                if self.actions >= CONTROL_ACTIONS_PER_SECOND {
                    Admit::Drop
                } else {
                    self.actions += 1;
                    if event.kind == ControlEvent::KEY_DOWN {
                        self.held_keys.insert(event.code);
                    } else if event.kind == ControlEvent::BUTTON_DOWN {
                        self.held_buttons.insert(event.code);
                    }
                    Admit::Yes
                }
            }
            ControlEvent::TEXT => {
                let chars = u16::try_from(event.text.as_str().chars().count()).unwrap_or(u16::MAX);
                let limit = u16::try_from(CONTROL_TEXT_MAX_CHARS).unwrap_or(u16::MAX);
                if self.chars.saturating_add(chars) > limit {
                    Admit::Drop
                } else {
                    self.chars = self.chars.saturating_add(chars);
                    Admit::Yes
                }
            }
            // An event kind this build does not know is ignored.
            _ => Admit::Drop,
        }
    }

    fn roll(&mut self, now: Instant) {
        if self
            .window_start
            .is_none_or(|start| now.duration_since(start) >= RATE_WINDOW)
        {
            // A window that ended without a flood breaks the streak.
            if self.window_start.is_some() && self.dropped < FLOOD_DROPS {
                self.strikes = 0;
            }
            self.window_start = Some(now);
            self.moves = 0;
            self.actions = 0;
            self.chars = 0;
            self.dropped = 0;
            self.struck = false;
        }
    }

    /// A window that dropped a flood is one strike; three in a row end the
    /// grant. `extra` counts drops the batch added.
    fn flood(&mut self, now: Instant, extra: u16) -> bool {
        self.roll(now);
        self.dropped = self.dropped.saturating_add(extra);
        if self.dropped < FLOOD_DROPS || self.struck {
            return false;
        }
        self.struck = true;
        self.strikes = self.strikes.saturating_add(1);
        self.strikes >= FLOOD_STRIKES
    }
}

/// A viewer's side of controlling the publication it watches.
#[derive(Clone, Debug, Default)]
pub(super) struct ControlAsk {
    state: AskState,
}

#[derive(Clone, Debug)]
enum AskState {
    Idle {
        rest_until: Option<Instant>,
    },
    Asked {
        since: Instant,
        sent: bool,
    },
    Controlling {
        grant_id: u64,
        sequence: u64,
        limiter: ClientLimiter,
    },
}

impl Default for AskState {
    fn default() -> Self {
        Self::Idle { rest_until: None }
    }
}

impl ControlAsk {
    /// Asks to control. Asking again while asked or controlling changes
    /// nothing; asking during the rest after a no is refused.
    pub(super) fn ask(&mut self, now: Instant) -> Result<bool, ScreenShareError> {
        match &self.state {
            AskState::Asked { .. } | AskState::Controlling { .. } => Ok(false),
            AskState::Idle {
                rest_until: Some(until),
            } if now < *until => Err(ScreenShareError::ControlTooSoon),
            AskState::Idle { .. } => {
                self.state = AskState::Asked {
                    since: now,
                    sent: false,
                };
                Ok(true)
            }
        }
    }

    /// The sharer's permission, its answer or a later change of it.
    pub(super) fn answered(
        &mut self,
        permission: ControlPermission,
        local: StreamPeer,
        now: Instant,
    ) -> ControlStatus {
        match permission.state {
            ControlPermission::AVAILABLE => {
                if matches!(self.state, AskState::Idle { .. }) {
                    self.state = AskState::Idle { rest_until: None };
                }
                ControlStatus::Available
            }
            ControlPermission::UNAVAILABLE => {
                if matches!(self.state, AskState::Idle { .. } | AskState::Asked { .. }) {
                    self.state = AskState::Idle { rest_until: None };
                }
                ControlStatus::Unavailable
            }
            ControlPermission::GRANTED => match permission.controller {
                Some(controller)
                    if controller == local
                        && permission.ext.grant_id.is_some_and(|id| id != 0)
                        && matches!(
                            self.state,
                            AskState::Asked { .. } | AskState::Controlling { .. }
                        ) =>
                {
                    let allow_shortcuts = permission.allow_shortcuts;
                    let grant_id = permission.ext.grant_id.expect("checked above");
                    // A broadcast of the grant this device already holds must
                    // not reset its sequence: the sharer still expects the
                    // next number above the last.
                    if !matches!(self.state, AskState::Controlling { .. }) {
                        self.state = AskState::Controlling {
                            grant_id,
                            sequence: 0,
                            limiter: ClientLimiter::default(),
                        };
                    }
                    ControlStatus::Granted { allow_shortcuts }
                }
                // The sharer still holds this viewer's pending request.
                controller => ControlStatus::Activity {
                    controller: controller.filter(|peer| *peer != local),
                },
            },
            ControlPermission::REVOKED => {
                if matches!(self.state, AskState::Asked { .. }) {
                    return ControlStatus::Activity { controller: None };
                }
                let was_controlling = matches!(self.state, AskState::Controlling { .. });
                self.state = AskState::Idle {
                    rest_until: Some(now + ASK_AGAIN_AFTER),
                };
                if was_controlling {
                    ControlStatus::Revoked
                } else {
                    ControlStatus::Activity { controller: None }
                }
            }
            ControlPermission::DECLINED => {
                let was_asked = matches!(self.state, AskState::Asked { .. });
                self.state = AskState::Idle {
                    rest_until: Some(now + ASK_AGAIN_AFTER),
                };
                if was_asked {
                    ControlStatus::Declined
                } else {
                    ControlStatus::Activity { controller: None }
                }
            }
            ControlPermission::EXPIRED => {
                let was_asked = matches!(self.state, AskState::Asked { .. });
                self.state = AskState::Idle {
                    rest_until: Some(now + ASK_AGAIN_AFTER),
                };
                if was_asked {
                    ControlStatus::Expired
                } else {
                    ControlStatus::Activity { controller: None }
                }
            }
            // A state this build does not know reads as unavailable.
            _ => ControlStatus::Unavailable,
        }
    }

    /// A request nobody answered within [`ASK_WAIT`] stops waiting.
    pub(super) fn tick(&mut self, now: Instant) -> Option<ControlStatus> {
        if let AskState::Asked { since, .. } = &self.state
            && now.duration_since(*since) >= ASK_WAIT
        {
            self.state = AskState::Idle {
                rest_until: Some(now + ASK_AGAIN_AFTER),
            };
            return Some(ControlStatus::Expired);
        }
        None
    }

    pub(super) const fn unsent(&self) -> bool {
        matches!(self.state, AskState::Asked { sent: false, .. })
    }

    pub(super) const fn mark_sent(&mut self) {
        if let AskState::Asked { sent, .. } = &mut self.state {
            *sent = true;
        }
    }

    /// Whether this viewer needs a link to the publisher itself: its
    /// request and its input go there, whatever relays its frames.
    pub(super) const fn wants_publisher(&self) -> bool {
        matches!(
            self.state,
            AskState::Asked { .. } | AskState::Controlling { .. }
        )
    }

    pub(super) const fn controlling(&self) -> bool {
        matches!(self.state, AskState::Controlling { .. })
    }

    /// The grant a controller gives back, whether it controlled anything.
    pub(super) fn release(&mut self) -> bool {
        let AskState::Controlling { .. } = self.state else {
            return false;
        };
        self.state = AskState::Idle { rest_until: None };
        true
    }

    /// The next batch this controller sends, with the events the client-side
    /// limits take and the next sequence; `None` when nothing is left.
    pub(super) fn batch(&mut self, events: &[ControlEvent], now: Instant) -> Option<ControlInput> {
        let AskState::Controlling {
            grant_id,
            sequence,
            limiter,
        } = &mut self.state
        else {
            return None;
        };
        let admitted = limiter.admit(events, now);
        if admitted.is_empty() {
            return None;
        }
        *sequence = sequence.saturating_add(1);
        Some(ControlInput {
            generation: 0,
            sequence: *sequence,
            events: BoundedVec::new(admitted).ok()?,
            ext: ControlInputExtensions {
                grant_id: Some(*grant_id),
                ..ControlInputExtensions::default()
            },
        })
    }

    #[cfg(test)]
    fn controlling_for(&self) -> Option<u64> {
        match self.state {
            AskState::Controlling { sequence, .. } => Some(sequence),
            _ => None,
        }
    }
}

/// The controller's own rate limits: it holds back what the sharer would
/// drop.
#[derive(Clone, Debug, Default)]
struct ClientLimiter {
    window_start: Option<Instant>,
    moves: u16,
    actions: u8,
    chars: u16,
    held_keys: BTreeSet<u16>,
    held_buttons: BTreeSet<u16>,
}

impl ClientLimiter {
    fn admit(&mut self, events: &[ControlEvent], now: Instant) -> Vec<ControlEvent> {
        if self
            .window_start
            .is_none_or(|start| now.duration_since(start) >= RATE_WINDOW)
        {
            self.window_start = Some(now);
            self.moves = 0;
            self.actions = 0;
            self.chars = 0;
        }
        let mut admitted = Vec::new();
        for event in events.iter().take(CONTROL_BATCH_MAX_EVENTS) {
            match event.kind {
                ControlEvent::MOVE => {
                    if self.moves < CONTROL_MOVES_PER_SECOND {
                        self.moves += 1;
                        admitted.push(event.clone());
                    }
                }
                ControlEvent::BUTTON_UP | ControlEvent::KEY_UP => {
                    let held = if event.kind == ControlEvent::KEY_UP {
                        self.held_keys.remove(&event.code)
                    } else {
                        self.held_buttons.remove(&event.code)
                    };
                    if held || self.actions < CONTROL_ACTIONS_PER_SECOND {
                        self.actions = self.actions.saturating_add(1);
                        admitted.push(event.clone());
                    }
                }
                ControlEvent::BUTTON_DOWN | ControlEvent::KEY_DOWN | ControlEvent::WHEEL => {
                    if self.actions < CONTROL_ACTIONS_PER_SECOND {
                        self.actions += 1;
                        if event.kind == ControlEvent::KEY_DOWN {
                            self.held_keys.insert(event.code);
                        } else if event.kind == ControlEvent::BUTTON_DOWN {
                            self.held_buttons.insert(event.code);
                        }
                        admitted.push(event.clone());
                    }
                }
                ControlEvent::TEXT => {
                    let chars =
                        u16::try_from(event.text.as_str().chars().count()).unwrap_or(u16::MAX);
                    let limit = u16::try_from(CONTROL_TEXT_MAX_CHARS).unwrap_or(u16::MAX);
                    if self.chars.saturating_add(chars) <= limit {
                        self.chars = self.chars.saturating_add(chars);
                        admitted.push(event.clone());
                    }
                }
                _ => {}
            }
        }
        admitted
    }
}

/// The app's unsupported default: mobile and tests that do not control.
#[derive(Debug)]
struct UnsupportedInjector;

impl InputInjector for UnsupportedInjector {
    fn availability(&self) -> ControlAvailability {
        ControlAvailability::Unsupported
    }

    fn platform(&self) -> ControlPlatform {
        ControlPlatform::Other
    }

    fn inject(&self, _event: &InjectEvent) -> Result<(), InjectError> {
        Err(InjectError::Unavailable)
    }
}

#[derive(Debug)]
struct NoWindows;

impl WindowJudge for NoWindows {
    fn app_window_at(&self, _x: i32, _y: i32) -> bool {
        false
    }

    fn foreground_is_app(&self) -> bool {
        false
    }
}

#[derive(Debug)]
struct NoIdle;

impl IdleSource for NoIdle {
    fn since_local_input(&self) -> Option<Duration> {
        None
    }
}

/// A test and swarm fake: records every event it is handed.
#[cfg(any(test, feature = "swarm-hooks"))]
#[derive(Debug)]
pub struct FakeInjector {
    pub events: Mutex<Vec<InjectEvent>>,
    pub releases: Mutex<Vec<InjectEvent>>,
    pub availability: Mutex<ControlAvailability>,
    pub platform: Mutex<ControlPlatform>,
    pub fail: Mutex<Option<InjectError>>,
    /// A key or button code whose release the platform refuses.
    pub refuse_release: Mutex<Option<u16>>,
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl Default for FakeInjector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl FakeInjector {
    #[must_use]
    pub fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            releases: Mutex::new(Vec::new()),
            availability: Mutex::new(ControlAvailability::Ready),
            platform: Mutex::new(ControlPlatform::Windows),
            fail: Mutex::new(None),
            refuse_release: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn recorded(&self) -> Vec<InjectEvent> {
        lock(&self.events).clone()
    }

    /// The events that took the release path.
    #[must_use]
    pub fn released(&self) -> Vec<InjectEvent> {
        lock(&self.releases).clone()
    }
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl InputInjector for FakeInjector {
    fn availability(&self) -> ControlAvailability {
        *lock(&self.availability)
    }

    fn platform(&self) -> ControlPlatform {
        *lock(&self.platform)
    }

    fn inject(&self, event: &InjectEvent) -> Result<(), InjectError> {
        if let Some(error) = *lock(&self.fail) {
            return Err(error);
        }
        lock(&self.events).push(event.clone());
        Ok(())
    }

    fn release(&self, event: &InjectEvent) -> Result<(), InjectError> {
        // Ups need no elevation precheck: a stop path works while an admin
        // window is in front.
        if *lock(&self.refuse_release) == Some(event.event.code) {
            return Err(InjectError::Failed);
        }
        match *lock(&self.fail) {
            None | Some(InjectError::Elevated) => {
                // A button release moves to its safe point first.
                if event.event.kind == ControlEvent::BUTTON_UP {
                    let mut moved = event.clone();
                    moved.event.kind = ControlEvent::MOVE;
                    lock(&self.events).push(moved.clone());
                    lock(&self.releases).push(moved);
                }
                lock(&self.events).push(event.clone());
                lock(&self.releases).push(event.clone());
                Ok(())
            }
            Some(error) => Err(error),
        }
    }
}

/// A test fake window resolver: the point or the foreground belongs to
/// Yappers when set.
#[cfg(any(test, feature = "swarm-hooks"))]
#[derive(Debug, Default)]
pub struct FakeWindows {
    pub app_point: Mutex<Option<(i32, i32)>>,
    pub foreground: Mutex<bool>,
    /// The foreground window is on another monitor than the shared one.
    pub off_monitor: Mutex<bool>,
    /// The point where the shell's taskbar is.
    pub shell_point: Mutex<Option<(i32, i32)>>,
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl WindowJudge for FakeWindows {
    fn app_window_at(&self, x: i32, y: i32) -> bool {
        *lock(&self.app_point) == Some((x, y))
    }

    fn foreground_is_app(&self) -> bool {
        *lock(&self.foreground)
    }

    fn foreground_on_monitor(&self, _monitor: MonitorRect) -> bool {
        !*lock(&self.off_monitor)
    }

    fn shell_window_at(&self, x: i32, y: i32) -> bool {
        *lock(&self.shell_point) == Some((x, y))
    }
}

/// A test fake local-input clock: real input and injected events are kept
/// apart, as the platform backends must keep them.
#[cfg(any(test, feature = "swarm-hooks"))]
#[derive(Debug)]
pub struct FakeIdle {
    /// Since the last real input; the only age that pauses injection.
    pub since: Mutex<Option<Duration>>,
    /// Since the last event the test injected; never consulted.
    pub injected: Mutex<Option<Duration>>,
    pub active: std::sync::atomic::AtomicBool,
    pub begins: std::sync::atomic::AtomicU32,
    pub ends: std::sync::atomic::AtomicU32,
    pub fail_begin: std::sync::atomic::AtomicBool,
    pub local: tokio::sync::watch::Sender<u64>,
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl Default for FakeIdle {
    fn default() -> Self {
        let (local, _) = tokio::sync::watch::channel(0);
        Self {
            since: Mutex::new(None),
            injected: Mutex::new(None),
            active: std::sync::atomic::AtomicBool::new(false),
            begins: std::sync::atomic::AtomicU32::new(0),
            ends: std::sync::atomic::AtomicU32::new(0),
            fail_begin: std::sync::atomic::AtomicBool::new(false),
            local,
        }
    }
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl FakeIdle {
    /// Report real input with no batch behind it.
    pub fn real_input(&self) {
        self.local.send_modify(|tick| *tick = tick.wrapping_add(1));
    }

    /// Record an injected event without touching the real-input clock.
    pub fn injected_event(&self) {
        *lock(&self.injected) = Some(Duration::ZERO);
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg(any(test, feature = "swarm-hooks"))]
impl IdleSource for FakeIdle {
    fn since_local_input(&self) -> Option<Duration> {
        *lock(&self.since)
    }

    fn begin(&self) -> bool {
        use std::sync::atomic::Ordering;
        if self.fail_begin.load(Ordering::Acquire) {
            return false;
        }
        self.begins.fetch_add(1, Ordering::AcqRel);
        self.active.store(true, Ordering::Release);
        true
    }

    fn end(&self) {
        use std::sync::atomic::Ordering;
        if self.active.swap(false, Ordering::AcqRel) {
            self.ends.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn local_input(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.local.subscribe())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ShareHub {
    /// `from` asks to control this device's screen publication.
    pub(super) fn sharer_control_request(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        generation: u64,
    ) {
        if !track.is_screen() || self.is_blocked(from) {
            return;
        }
        if !self.scope.control.controllable() {
            self.send_to(
                from,
                super::hub::control_permission(
                    track,
                    ControlPermission {
                        generation,
                        state: ControlPermission::UNAVAILABLE,
                        allow_shortcuts: false,
                        controller: None,
                        ext: ControlPermissionExtensions::default(),
                    },
                ),
            );
            return;
        }
        if self.scope.control.monitor().is_none() {
            return;
        }
        let controller = self
            .with_control_board(track, generation, |_, sharer| {
                if !sharer.watched_by(from) {
                    return None;
                }
                sharer
                    .control
                    .request(from, Instant::now())
                    .then(|| sharer.control.controls())
            })
            .flatten();
        if let Some(controls) = controller {
            self.emit_controls(track, generation, controls);
        }
    }

    /// The sharer answers a waiting control request.
    pub(super) fn answer_control(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
        allow_shortcuts: bool,
    ) -> Result<(), ScreenShareError> {
        if allow
            && (self.scope.control.availability() != ControlAvailability::Ready
                || !self.scope.control.controllable())
        {
            return Err(ScreenShareError::ControlUnavailable);
        }
        let (generation, answer) = self
            .with_publication_ref(track, |sharer| {
                let now = Instant::now();
                let answer = sharer.control.answer(
                    viewer,
                    allow,
                    allow_shortcuts,
                    sharer.generation,
                    now,
                )?;
                Ok::<_, ScreenShareError>((sharer.generation, answer))
            })
            .ok_or(ScreenShareError::NotLive)??;
        if let Some(ended) = answer.ended {
            self.end_control_for(track, generation, ended, ControlEnd::Replaced);
        }
        if allow && !self.scope.control.control_started() {
            // No hardware-only local-input source here: never grant without
            // the rule that the sharer's own input wins.
            let _ = self.with_publication_ref(track, |sharer| {
                sharer.control.release(viewer, Instant::now());
                sharer.emit(super::SharerEvent::Controls {
                    controls: sharer.control.controls(),
                    availability: ControlAvailability::Unsupported,
                });
            });
            self.sync_control_session();
            self.send_to(
                viewer,
                super::hub::control_permission(
                    track,
                    ControlPermission {
                        generation,
                        state: ControlPermission::UNAVAILABLE,
                        allow_shortcuts: false,
                        controller: None,
                        ext: ControlPermissionExtensions::default(),
                    },
                ),
            );
            return Err(ScreenShareError::ControlUnavailable);
        }
        if allow {
            super::log::control_start(&super::log::short_peer(viewer));
        }
        self.send_to(
            viewer,
            super::hub::control_permission(track, answer.permission),
        );
        self.broadcast_control_to(track, generation, Some(viewer));
        self.emit_controls_now(track);
        Ok(())
    }

    /// The sharer takes control back from `viewer`.
    pub(super) fn revoke_control(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        let generation = self
            .with_publication_ref(track, |sharer| {
                sharer.control.revoke(viewer, Instant::now())?;
                Ok::<_, ScreenShareError>(sharer.generation)
            })
            .ok_or(ScreenShareError::NotLive)??;
        self.end_control_for(track, generation, viewer, ControlEnd::Revoked);
        self.broadcast_control_to(track, generation, Some(viewer));
        self.emit_controls_now(track);
        Ok(())
    }

    /// The emergency hotkey or another local stop ends control and waiting requests.
    pub(super) fn stop_control(&mut self, track: TrackKind, reason: ControlEnd) -> bool {
        let Some((generation, controller, cancelled)) =
            self.with_publication_ref(track, |sharer| {
                let now = Instant::now();
                let controller = sharer.control.controls().controller;
                if let Some(controller) = controller {
                    sharer.control.release(controller, now);
                }
                let cancelled = sharer.control.cancel_requests(now);
                (sharer.generation, controller, cancelled)
            })
        else {
            return false;
        };
        for viewer in &cancelled {
            self.send_to(
                *viewer,
                super::hub::control_permission(
                    track,
                    ControlPermission {
                        generation,
                        state: ControlPermission::EXPIRED,
                        allow_shortcuts: false,
                        controller: None,
                        ext: ControlPermissionExtensions::default(),
                    },
                ),
            );
        }
        let Some(controller) = controller else {
            if !cancelled.is_empty() {
                self.emit_controls_now(track);
                return true;
            }
            return false;
        };
        self.end_control_for(track, generation, controller, reason);
        self.broadcast_control_to(track, generation, Some(controller));
        self.emit_controls_now(track);
        true
    }

    /// The controller gives control back.
    pub(super) fn release_control(&mut self, from: StreamPeer, track: TrackKind, generation: u64) {
        let Some(current) = self.with_control_board(track, generation, |_, sharer| {
            sharer
                .control
                .released(from, generation, Instant::now())
                .then_some(sharer.generation)
        }) else {
            return;
        };
        let Some(generation) = current else {
            return;
        };
        self.end_control_for(track, generation, from, ControlEnd::Released);
        self.broadcast_control_to(track, generation, Some(from));
        self.emit_controls_now(track);
    }

    /// One input batch from `from`'s own link. It is never relayed: the
    /// batch is injected here or dropped.
    pub(super) fn sharer_control_input(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        input: hub_core::video_media::ControlInput,
    ) {
        let generation = input.generation;
        let accepted = self.with_control_board(track, generation, |_, sharer| {
            sharer.control.input(
                from,
                generation,
                input.ext.grant_id.unwrap_or(0),
                input.sequence,
                input.events.as_slice(),
                Instant::now(),
            )
        });
        let Some(accepted) = accepted else {
            return;
        };
        match accepted {
            Some(AcceptedInput::Events(events)) => {
                let allow_shortcuts = self
                    .published
                    .get(&track)
                    .is_some_and(|sharer| sharer.control.controls().allow_shortcuts);
                let report = self.scope.control.inject(&events, allow_shortcuts);
                let Some(sharer) = self.published.get_mut(&track) else {
                    return;
                };
                if (report.elevated
                    || report.app_window
                    || report.off_monitor
                    || report.shell_window
                    || report.blocked_shortcut
                    || report.failed)
                    && sharer.control.note_skip(from, report)
                {
                    super::log::control_injection_blocked(&super::log::short_peer(from), report);
                }
                // A pointer only passing over Yappers is no news; a click or a key is.
                let acts = events.iter().any(|event| {
                    matches!(
                        event.kind,
                        ControlEvent::BUTTON_DOWN | ControlEvent::KEY_DOWN | ControlEvent::TEXT
                    )
                });
                let blocked = if report.elevated {
                    Some(ControlBlocked::Elevated)
                } else {
                    (report.app_window && acts).then_some(ControlBlocked::AppWindow)
                };
                if let Some(blocked) = blocked
                    && sharer.control.note_blocked(from, blocked)
                {
                    sharer.emit(super::SharerEvent::ControlBlocked(blocked));
                }
            }
            Some(AcceptedInput::Flood) => {
                super::log::control_stop(&super::log::short_peer(from), "flood");
                self.end_control_for(track, generation, from, ControlEnd::Flood);
                self.broadcast_control_to(track, generation, Some(from));
                self.emit_controls_now(track);
            }
            None => {}
        }
    }

    /// Every publication's unanswered request expires, and control with no
    /// input for ten minutes ends.
    pub(super) fn control_tick(&mut self, track: TrackKind) {
        let availability = self.control_availability();
        let Some((generation, expired, idle, changed)) =
            self.with_publication_ref(track, |sharer| {
                let now = Instant::now();
                let expired = sharer.control.expire(now);
                let idle = sharer.control.idle_ended(now);
                let changed = sharer.control.told.replace(availability) != Some(availability);
                (sharer.generation, expired, idle, changed)
            })
        else {
            return;
        };
        let expired_any = !expired.is_empty() || changed;
        for viewer in expired {
            self.send_to(
                viewer,
                super::hub::control_permission(
                    track,
                    ControlPermission {
                        generation,
                        state: ControlPermission::EXPIRED,
                        allow_shortcuts: false,
                        controller: None,
                        ext: ControlPermissionExtensions::default(),
                    },
                ),
            );
        }
        if expired_any {
            self.emit_controls_now(track);
        }
        if let Some(controller) = idle {
            super::log::control_stop(&super::log::short_peer(controller), "idle");
            self.end_control_for(track, generation, controller, ControlEnd::Idle);
            self.broadcast_control_to(track, generation, Some(controller));
            self.emit_controls_now(track);
        }
    }

    /// Control ends with the publication: its board, held input and viewer
    /// notices.
    pub(super) fn end_control_with_share(&mut self, track: TrackKind, generation: u64) {
        let controller = self
            .published
            .get(&track)
            .and_then(|sharer| sharer.control.controls().controller);
        if let Some(controller) = controller {
            self.scope.control.control_ended();
            super::log::control_stop(&super::log::short_peer(controller), "share-end");
            self.send_to(
                controller,
                super::hub::control_permission(
                    track,
                    ControlPermission {
                        generation,
                        state: ControlPermission::REVOKED,
                        allow_shortcuts: false,
                        controller: None,
                        ext: ControlPermissionExtensions::default(),
                    },
                ),
            );
            if let Some(sharer) = self.published.get(&track) {
                sharer.emit(super::SharerEvent::ControlEnded(ControlEnd::ShareEnded));
            }
        }
        self.scope.control.set_monitor(None);
    }

    fn end_control_for(
        &mut self,
        track: TrackKind,
        generation: u64,
        controller: StreamPeer,
        reason: ControlEnd,
    ) {
        self.scope.control.control_ended();
        super::log::control_stop(&super::log::short_peer(controller), log_reason(reason));
        self.send_to(
            controller,
            super::hub::control_permission(
                track,
                ControlPermission {
                    generation,
                    state: ControlPermission::REVOKED,
                    allow_shortcuts: false,
                    controller: None,
                    ext: ControlPermissionExtensions::default(),
                },
            ),
        );
        if let Some(sharer) = self.published.get(&track) {
            sharer.emit(super::SharerEvent::ControlEnded(reason));
        }
    }

    /// Whether this device can control the current screen share.
    pub(super) fn control_availability(&self) -> ControlAvailability {
        if self.scope.control.controllable() {
            self.scope.control.availability()
        } else {
            ControlAvailability::Unsupported
        }
    }

    /// A newly admitted viewer hears whether this screen can be controlled
    /// and who controls it, so its button and banner start right.
    pub(super) fn announce_control(&mut self, viewer: StreamPeer, track: TrackKind) {
        let Some(generation) = self.published.get(&track).map(|sharer| sharer.generation) else {
            return;
        };
        let Some(permission) = self.published.get(&track).map(|sharer| {
            let controls = sharer.control.controls();
            if self.scope.control.controllable() {
                ControlPermission {
                    generation,
                    state: if controls.controller.is_some() {
                        ControlPermission::GRANTED
                    } else {
                        ControlPermission::AVAILABLE
                    },
                    allow_shortcuts: controls.allow_shortcuts,
                    controller: controls.controller,
                    ext: permission_ext(controls.grant_id),
                }
            } else {
                ControlPermission {
                    generation,
                    state: ControlPermission::UNAVAILABLE,
                    allow_shortcuts: false,
                    controller: None,
                    ext: ControlPermissionExtensions::default(),
                }
            }
        }) else {
            return;
        };
        self.send_to(viewer, super::hub::control_permission(track, permission));
    }

    /// Tells every watcher who controls now, or that no one does.
    pub(super) fn broadcast_control(&mut self, track: TrackKind, generation: u64) {
        self.broadcast_control_to(track, generation, None);
    }

    /// [`Self::broadcast_control`] but for `except`, which already got the
    /// answer on its own link.
    pub(super) fn broadcast_control_to(
        &mut self,
        track: TrackKind,
        generation: u64,
        except: Option<StreamPeer>,
    ) {
        let ready = self.scope.control.controllable();
        let Some(permission) = self.published.get(&track).map(|sharer| {
            let controls = sharer.control.controls();
            ControlPermission {
                generation,
                state: if controls.controller.is_some() {
                    ControlPermission::GRANTED
                } else if ready {
                    ControlPermission::AVAILABLE
                } else {
                    ControlPermission::UNAVAILABLE
                },
                allow_shortcuts: controls.allow_shortcuts,
                controller: controls.controller,
                ext: permission_ext(controls.grant_id),
            }
        }) else {
            return;
        };
        let Some(viewers) = self.published.get(&track).map(|sharer| {
            let mut viewers: Vec<StreamPeer> = sharer.tree.viewers();
            viewers.extend(sharer.queue.iter().map(|queued| queued.viewer));
            viewers
        }) else {
            return;
        };
        for viewer in viewers {
            if Some(viewer) == except {
                continue;
            }
            self.send_to(
                viewer,
                super::hub::control_permission(track, permission.clone()),
            );
        }
    }

    fn emit_controls(&mut self, track: TrackKind, _generation: u64, controls: Controls) {
        if let Some(sharer) = self.published.get(&track) {
            sharer.emit(super::SharerEvent::Controls {
                controls,
                availability: self.control_availability(),
            });
        }
        self.sync_control_session();
    }

    fn emit_controls_now(&mut self, track: TrackKind) {
        let availability = self.control_availability();
        let Some(controls) = self
            .published
            .get(&track)
            .map(|sharer| sharer.control.controls())
        else {
            return;
        };
        if let Some(sharer) = self.published.get(&track) {
            sharer.emit(super::SharerEvent::Controls {
                controls,
                availability,
            });
        }
        self.sync_control_session();
    }

    /// Publishes whether any share here has a pending request or live controller.
    pub(super) fn sync_control_session(&self) {
        let active = self.published.values().any(|sharer| {
            let controls = sharer.control.controls();
            !controls.requests.is_empty() || controls.controller.is_some()
        });
        self.scope.control.set_control_session(active);
    }

    /// Runs `action` on the publication of `track` when `generation` is its
    /// own.
    fn with_control_board<T>(
        &mut self,
        track: TrackKind,
        generation: u64,
        action: impl FnOnce(&mut Self, &mut super::sharer::Sharer) -> T,
    ) -> Option<T> {
        if self
            .published
            .get(&track)
            .is_none_or(|sharer| sharer.generation != generation)
        {
            return None;
        }
        self.with_publication(track, action)
    }

    /// The focused viewer asks to control the screen it watches.
    pub(super) fn request_control(&mut self) -> Result<(), ScreenShareError> {
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        if !viewer.track.is_screen() {
            return Err(ScreenShareError::NotWatching);
        }
        let generation = viewer.generation().ok_or(ScreenShareError::NotWatching)?;
        if !viewer.control.ask(Instant::now())? {
            return Ok(());
        }
        let (sharer, track) = (viewer.sharer, viewer.track);
        self.metadata_dirty = true;
        self.send_control_request(sharer, track, generation);
        Ok(())
    }

    /// Sends the focused viewer's waiting control request when a link to its
    /// publisher stands.
    fn send_control_request(&mut self, sharer: StreamPeer, track: TrackKind, generation: u64) {
        if self.link_of(sharer).is_none() {
            return;
        }
        self.send_to(sharer, StreamControl::ControlRequest { track, generation });
        if let Some(viewer) = self.focus.as_mut() {
            viewer.control.mark_sent();
        }
    }

    /// A link to `peer` came up: a control request that waited for it goes
    /// out.
    pub(super) fn control_link_up(&mut self, peer: StreamPeer) {
        let keys: Vec<_> = self
            .subscriptions
            .iter()
            .filter(|(_, viewer)| viewer.sharer == peer && viewer.control.unsent())
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                let Some(generation) = hub.focus.as_ref().and_then(|viewer| viewer.generation())
                else {
                    return;
                };
                hub.send_control_request(key.0, key.1, generation);
            });
        }
    }

    /// The publisher's permission for the focused viewer, or its answer.
    pub(super) fn viewer_control_permission(&mut self, permission: ControlPermission) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if viewer.generation() != Some(permission.generation) {
            return;
        }
        let status = viewer
            .control
            .answered(permission, self.scope.local, Instant::now());
        viewer.emit(super::ViewerEvent::Control(status));
        if matches!(status, ControlStatus::Granted { .. }) {
            self.scope.control.release_all();
        }
        self.metadata_dirty = true;
    }

    /// The one-second check of the focused viewer's request.
    pub(super) fn viewer_control_tick(&mut self) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if let Some(status) = viewer.control.tick(Instant::now()) {
            viewer.emit(super::ViewerEvent::Control(status));
            self.metadata_dirty = true;
        }
    }

    /// The application's batch of this device's input on the screen watch
    /// `id` follows: dropped unless this device controls it.
    pub(super) fn send_control_input(
        &mut self,
        id: u64,
        events: Vec<ControlEvent>,
    ) -> Result<(), ScreenShareError> {
        let _ = id;
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        let generation = viewer.generation().ok_or(ScreenShareError::NotWatching)?;
        let Some(mut input) = viewer.control.batch(&events, Instant::now()) else {
            return Err(ScreenShareError::NotControlling);
        };
        input.generation = generation;
        let (sharer, track) = (viewer.sharer, viewer.track);
        self.send_to(sharer, StreamControl::ControlInput { track, input });
        Ok(())
    }

    /// Releases this device's control of the screen watch `id` follows.
    pub(super) fn release_viewer_control(&mut self, id: u64) -> Result<(), ScreenShareError> {
        let _ = id;
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        let generation = viewer.generation().ok_or(ScreenShareError::NotWatching)?;
        if !viewer.control.release() {
            return Err(ScreenShareError::NotControlling);
        }
        let (sharer, track) = (viewer.sharer, viewer.track);
        self.send_to(sharer, StreamControl::ControlRelease { track, generation });
        Ok(())
    }
}

const fn log_reason(reason: ControlEnd) -> &'static str {
    match reason {
        ControlEnd::Released => "released",
        ControlEnd::Revoked => "revoked",
        ControlEnd::ControllerLeft => "controller-left",
        ControlEnd::Idle => "idle",
        ControlEnd::Flood => "flood",
        ControlEnd::AppLocked => "app-lock",
        ControlEnd::ChatLocked => "chat-lock",
        ControlEnd::ScreenLocked => "screen-lock",
        ControlEnd::ShareEnded => "share-end",
        ControlEnd::Replaced => "replaced",
        ControlEnd::Hotkey => "hotkey",
        ControlEnd::HookLost => "hook-lost",
    }
}

/// The swarm's control probe (rank 68, `apps/yappers-swarm`): asks, grants, injects a fake batch,
/// revokes and checks the fake injector and the released key. Compiled only under the swarm
/// hooks; it never runs in a product build.
#[cfg(feature = "swarm-hooks")]
pub fn swarm_probe() -> Result<serde_json::Value, String> {
    use hub_core::{
        bounded::BoundedString,
        ids::{AccountId, DeviceId},
    };

    let peer = StreamPeer {
        account_id: AccountId::from_bytes([0x61; 32]),
        device_id: DeviceId::from_bytes([0x62; 32]),
    };
    let now = Instant::now();
    let mut board = ControlBoard::default();
    if !board.request(peer, now) {
        return Err("the request was not taken".into());
    }
    let answer = board
        .answer(peer, true, false, 7, now)
        .map_err(|error| error.to_string())?;
    if !answer.permission.granted() {
        return Err("the grant was not granted".into());
    }
    let key = ControlEvent {
        kind: ControlEvent::KEY_DOWN,
        modifiers: 0,
        x: 0,
        y: 0,
        code: ControlKey::CONTROL.0,
        text: BoundedString::new(String::new()).map_err(|error| error.to_string())?,
    };
    let movement = ControlEvent {
        kind: ControlEvent::MOVE,
        x: 32_767,
        y: 32_767,
        ..key.clone()
    };
    let grant_id = answer
        .permission
        .ext
        .grant_id
        .ok_or("the grant has no id")?;
    let Some(AcceptedInput::Events(events)) =
        board.input(peer, 7, grant_id, 1, &[key, movement], now)
    else {
        return Err("the batch was not taken".into());
    };
    let injector = Arc::new(FakeInjector::new());
    let control = RemoteControl::new(
        Arc::clone(&injector) as Arc<dyn InputInjector>,
        Arc::new(FakeWindows::default()) as Arc<dyn WindowJudge>,
        Arc::new(FakeIdle::default()) as Arc<dyn IdleSource>,
    );
    control.set_monitor(Some(MonitorRect {
        x: 0,
        y: 0,
        width: 1_000,
        height: 1_000,
    }));
    if !control.control_started() {
        return Err("no hardware-only local input source".into());
    }
    let report = control.inject(&events, false);
    if report.injected != 2 {
        return Err(format!("injected {}", report.injected));
    }
    board.revoke(peer, now).map_err(|error| error.to_string())?;
    control.control_ended();
    let recorded = injector.recorded();
    let released = recorded.iter().any(|event| {
        event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::CONTROL.0
    });
    if board.controls().controller.is_some() || !released {
        return Err("the revoke did not end control or release the key".into());
    }
    Ok(serde_json::json!({
        "requested": true,
        "granted": true,
        "injected": report.injected,
        "released": released,
        "revoked": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::{AccountId, DeviceId};

    fn peer(seed: u8) -> StreamPeer {
        StreamPeer {
            account_id: AccountId::from_bytes([seed; 32]),
            device_id: DeviceId::from_bytes([seed; 32]),
        }
    }

    fn event(kind: u8) -> ControlEvent {
        ControlEvent {
            kind,
            modifiers: 0,
            x: 0,
            y: 0,
            code: 0,
            text: BoundedString::new(String::new()).unwrap(),
        }
    }

    fn text(value: &str) -> ControlEvent {
        ControlEvent {
            kind: ControlEvent::TEXT,
            modifiers: 0,
            x: 0,
            y: 0,
            code: 0,
            text: BoundedString::new(value.to_owned()).unwrap(),
        }
    }

    fn granted(board: &mut ControlBoard, viewer: StreamPeer, now: Instant) {
        assert!(board.request(viewer, now));
        board.answer(viewer, true, false, 1, now).unwrap();
    }

    /// One batch under the board's current grant id.
    fn board_input(
        board: &mut ControlBoard,
        viewer: StreamPeer,
        generation: u64,
        sequence: u64,
        events: &[ControlEvent],
        now: Instant,
    ) -> Option<AcceptedInput> {
        let id = board.controls().grant_id.unwrap_or(0);
        board.input(viewer, generation, id, sequence, events, now)
    }

    #[test]
    fn a_request_waits_until_allowed_and_an_answer_without_one_is_refused() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        assert!(board.request(viewer, now));
        assert!(!board.request(viewer, now));
        assert_eq!(board.controls().requests, vec![viewer]);
        assert_eq!(board.controls().controller, None);
        assert_eq!(
            board
                .answer(viewer, true, false, 1, now)
                .unwrap()
                .permission
                .state,
            ControlPermission::GRANTED
        );
        assert_eq!(board.controls().controller, Some(viewer));
        assert!(board.controls().requests.is_empty());
        assert_eq!(
            board.answer(viewer, true, false, 1, now).err(),
            Some(ScreenShareError::NoControlRequest)
        );
    }

    #[test]
    fn a_decline_rests_the_viewer_and_an_unanswered_request_expires() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        assert!(board.request(viewer, now));
        assert_eq!(
            board
                .answer(viewer, false, false, 1, now)
                .unwrap()
                .permission
                .state,
            ControlPermission::DECLINED
        );
        assert!(!board.request(viewer, now + Duration::from_secs(9)));
        assert!(board.request(viewer, now + ASK_AGAIN_AFTER));

        let mut board = ControlBoard::default();
        let other = peer(2);
        assert!(board.request(other, now));
        assert!(board.expire(now + Duration::from_secs(29)).is_empty());
        assert_eq!(board.expire(now + REQUEST_EXPIRY), vec![other]);
        assert!(!board.request(other, now + REQUEST_EXPIRY));
    }

    #[test]
    fn only_one_controller_holds_the_grant() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let (first, second) = (peer(1), peer(2));
        granted(&mut board, first, now);
        assert!(board.request(second, now));
        let answer = board.answer(second, true, true, 1, now).unwrap();
        assert_eq!(answer.ended, Some(first));
        assert_eq!(board.controls().controller, Some(second));
        assert!(board.controls().allow_shortcuts);
        assert_eq!(
            board_input(&mut board, first, 1, 1, &[event(ControlEvent::MOVE)], now),
            None
        );
        assert!(board_input(&mut board, second, 1, 1, &[event(ControlEvent::MOVE)], now).is_some());
        // The replaced controller rests before asking again.
        assert!(!board.request(first, now + Duration::from_secs(5)));
    }

    #[test]
    fn a_revoke_release_and_leave_end_the_grant() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        assert_eq!(board.revoke(viewer, now), Ok(()));
        assert_eq!(board.controls().controller, None);
        assert_eq!(
            board.revoke(viewer, now),
            Err(ScreenShareError::NotControlling)
        );
        assert_eq!(
            board_input(&mut board, viewer, 1, 1, &[event(ControlEvent::MOVE)], now),
            None
        );

        granted(&mut board, viewer, now + ASK_AGAIN_AFTER);
        assert!(board.released(viewer, 1, now + ASK_AGAIN_AFTER));
        assert_eq!(board.controls().controller, None);

        granted(&mut board, viewer, now + 2 * ASK_AGAIN_AFTER);
        assert!(board.remove(viewer, now + 2 * ASK_AGAIN_AFTER));
        assert_eq!(board.controls().controller, None);
    }

    #[test]
    fn leaving_and_coming_back_never_skips_the_rest() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        // A no rests the viewer; an unsubscribe and a new subscribe keep it.
        assert!(board.request(viewer, now));
        assert!(board.answer(viewer, false, false, 1, now).is_ok());
        assert!(!board.remove(viewer, now));
        assert!(!board.request(viewer, now + Duration::from_secs(1)));
        // A waiting request that leaves rests too: no new toast at once.
        let other = peer(2);
        assert!(board.request(other, now));
        assert!(!board.remove(other, now));
        assert!(board.controls().requests.is_empty());
        assert!(!board.request(other, now + Duration::from_secs(1)));
        // The rest is over: asking works again.
        let later = now + ASK_AGAIN_AFTER;
        assert!(board.expire(later).is_empty());
        assert!(board.request(viewer, later));
        assert!(board.request(other, later));
    }

    #[test]
    fn replay_old_generations_and_old_sequences_are_dropped() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        assert!(board_input(&mut board, viewer, 1, 2, &[event(ControlEvent::MOVE)], now).is_some());
        assert_eq!(
            board_input(&mut board, viewer, 1, 2, &[event(ControlEvent::MOVE)], now),
            None
        );
        assert_eq!(
            board_input(&mut board, viewer, 1, 1, &[event(ControlEvent::MOVE)], now),
            None
        );
        assert_eq!(
            board_input(&mut board, viewer, 2, 3, &[event(ControlEvent::MOVE)], now),
            None
        );
        // A gap is fine: a lost batch never blocks the next.
        assert!(board_input(&mut board, viewer, 1, 9, &[event(ControlEvent::MOVE)], now).is_some());
        // A forged peer never acts, even with the right generation.
        assert_eq!(
            board_input(
                &mut board,
                peer(9),
                1,
                10,
                &[event(ControlEvent::MOVE)],
                now
            ),
            None
        );
    }

    #[test]
    fn a_controller_is_rate_limited_and_drops_excess() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        let moves = vec![event(ControlEvent::MOVE); 32];
        let mut admitted = 0;
        for sequence in 1..=4_u64 {
            let Some(AcceptedInput::Events(accepted)) =
                board_input(&mut board, viewer, 1, sequence, &moves, now)
            else {
                panic!("the move batches are taken");
            };
            admitted += accepted.len();
        }
        assert_eq!(admitted, usize::from(CONTROL_MOVES_PER_SECOND));
        // One more move this second is dropped, never past the 120 budget.
        assert_eq!(
            board_input(
                &mut board,
                viewer,
                1,
                5,
                &[
                    ControlEvent {
                        x: 12,
                        ..event(ControlEvent::MOVE)
                    },
                    ControlEvent {
                        x: 34,
                        ..event(ControlEvent::MOVE)
                    },
                ],
                now,
            ),
            None
        );
        // The next second takes moves again.
        let Some(AcceptedInput::Events(accepted)) = board_input(
            &mut board,
            viewer,
            1,
            6,
            &[ControlEvent {
                x: 34,
                ..event(ControlEvent::MOVE)
            }],
            now + RATE_WINDOW,
        ) else {
            panic!("a new second takes a move");
        };
        assert_eq!(accepted.len(), 1);

        // Buttons and keys have their own budget, and the same second counts them.
        let actions = vec![event(ControlEvent::KEY_DOWN); 32];
        let Some(AcceptedInput::Events(accepted)) =
            board_input(&mut board, viewer, 1, 7, &actions, now + RATE_WINDOW)
        else {
            panic!("the first action batch is taken");
        };
        assert_eq!(accepted.len(), usize::from(CONTROL_ACTIONS_PER_SECOND));

        // Text is counted by characters.
        let Some(AcceptedInput::Events(accepted)) = board_input(
            &mut board,
            viewer,
            1,
            8,
            &[text("a"), text(&"b".repeat(199))],
            now + RATE_WINDOW,
        ) else {
            panic!("the text fits");
        };
        assert_eq!(accepted.len(), 2);
        assert_eq!(
            board_input(&mut board, viewer, 1, 9, &[text("c")], now + RATE_WINDOW),
            None,
            "the text budget is spent for this second"
        );
    }

    #[test]
    fn a_spent_action_budget_still_lets_a_held_key_up_through() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        let downs: Vec<ControlEvent> = (1..=CONTROL_ACTIONS_PER_SECOND)
            .map(|code| key_event(ControlEvent::KEY_DOWN, u16::from(code), 0))
            .collect();
        let Some(AcceptedInput::Events(accepted)) =
            board_input(&mut board, viewer, 1, 1, &downs, now)
        else {
            panic!("the key downs are taken");
        };
        assert_eq!(accepted.len(), usize::from(CONTROL_ACTIONS_PER_SECOND));
        // The budget is spent, yet the up of a key this grant sent down is
        // never dropped.
        let Some(AcceptedInput::Events(accepted)) = board_input(
            &mut board,
            viewer,
            1,
            2,
            &[key_event(ControlEvent::KEY_UP, 1, 0)],
            now,
        ) else {
            panic!("a held key's up always goes through");
        };
        assert_eq!(accepted.len(), 1);
    }

    #[test]
    fn a_sustained_flood_ends_the_grant() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        let flood = vec![event(ControlEvent::BUTTON_DOWN); CONTROL_BATCH_MAX_EVENTS];
        let mut ended = 0;
        let mut sequence = 0_u64;
        for second in 0..FLOOD_STRIKES {
            let at = now + RATE_WINDOW * u32::from(second);
            // The first batch spends the action budget; the next two are
            // dropped whole.
            let mut flooded = false;
            for _ in 0..3 {
                sequence += 1;
                match board_input(&mut board, viewer, 1, sequence, &flood, at) {
                    Some(AcceptedInput::Flood) => flooded = true,
                    Some(AcceptedInput::Events(_)) => {}
                    None => {}
                }
            }
            if flooded {
                ended += 1;
            }
        }
        assert_eq!(ended, 1, "the third strike ends the grant");
        assert_eq!(board.controls().controller, None);
    }

    #[test]
    fn ten_minutes_without_input_end_control() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        assert_eq!(
            board.idle_ended(now + IDLE_END - Duration::from_secs(1)),
            None
        );
        assert_eq!(board.idle_ended(now + IDLE_END), Some(viewer));
        assert_eq!(board.controls().controller, None);
    }

    #[test]
    fn a_viewer_asks_once_waits_and_rests_after_a_no() {
        let now = Instant::now();
        let mut ask = ControlAsk::default();
        assert_eq!(ask.ask(now), Ok(true));
        assert!(ask.unsent() && ask.wants_publisher());
        ask.mark_sent();
        assert_eq!(ask.ask(now), Ok(false));
        let declined = ControlPermission {
            generation: 1,
            state: ControlPermission::DECLINED,
            allow_shortcuts: false,
            controller: None,
            ext: ControlPermissionExtensions::default(),
        };
        assert_eq!(
            ask.answered(declined, peer(1), now),
            ControlStatus::Declined
        );
        assert_eq!(
            ask.ask(now + Duration::from_secs(5)),
            Err(ScreenShareError::ControlTooSoon)
        );
        assert_eq!(ask.ask(now + ASK_AGAIN_AFTER), Ok(true));
        assert_eq!(
            ask.tick(now + ASK_AGAIN_AFTER + Duration::from_secs(34)),
            None
        );
        assert_eq!(
            ask.tick(now + ASK_AGAIN_AFTER + ASK_WAIT),
            Some(ControlStatus::Expired)
        );
    }

    #[test]
    fn a_granted_viewer_builds_batches_until_revoked() {
        let now = Instant::now();
        let local = peer(1);
        let mut ask = ControlAsk::default();
        ask.ask(now).unwrap();
        let granted = ControlPermission {
            generation: 1,
            state: ControlPermission::GRANTED,
            allow_shortcuts: true,
            controller: Some(local),
            ext: permission_ext(Some(1)),
        };
        assert_eq!(
            ask.answered(granted.clone(), local, now),
            ControlStatus::Granted {
                allow_shortcuts: true
            }
        );
        assert!(ask.wants_publisher() && ask.controlling());
        let batch = ask.batch(&[event(ControlEvent::MOVE)], now).unwrap();
        assert_eq!(batch.sequence, 1);
        assert_eq!(ask.controlling_for(), Some(1));
        // A later broadcast of the same grant keeps the sequence moving.
        assert_eq!(
            ask.answered(granted.clone(), local, now),
            ControlStatus::Granted {
                allow_shortcuts: true
            }
        );
        assert_eq!(ask.controlling_for(), Some(1));
        assert_eq!(
            ask.batch(&[event(ControlEvent::MOVE)], now)
                .unwrap()
                .sequence,
            2
        );
        assert!(ask.release());
        assert!(!ask.controlling());
        assert_eq!(
            ask.answered(granted.clone(), local, now),
            ControlStatus::Activity { controller: None }
        );
        let revoked = ControlPermission {
            state: ControlPermission::REVOKED,
            ..granted
        };
        assert_eq!(
            ask.answered(revoked, local, now),
            ControlStatus::Activity { controller: None }
        );
    }

    #[test]
    fn another_grant_keeps_the_request_open() {
        let now = Instant::now();
        let local = peer(1);
        let other = peer(2);
        let mut ask = ControlAsk::default();
        ask.ask(now).unwrap();
        let permission = ControlPermission {
            generation: 1,
            state: ControlPermission::GRANTED,
            allow_shortcuts: false,
            controller: Some(other),
            ext: permission_ext(Some(1)),
        };
        assert_eq!(
            ask.answered(permission.clone(), local, now),
            ControlStatus::Activity {
                controller: Some(other)
            }
        );
        assert!(ask.wants_publisher());
        let mut timeout = ask.clone();
        assert_eq!(timeout.tick(now + ASK_WAIT), Some(ControlStatus::Expired));
        for (state, expected) in [
            (ControlPermission::DECLINED, ControlStatus::Declined),
            (ControlPermission::EXPIRED, ControlStatus::Expired),
        ] {
            let mut waiting = ask.clone();
            let mut refusal = permission.clone();
            refusal.state = state;
            refusal.controller = None;
            assert_eq!(waiting.answered(refusal, local, now), expected);
            assert!(!waiting.wants_publisher());
        }
        let mut answer = permission;
        answer.controller = None;
        answer.state = ControlPermission::AVAILABLE;
        assert_eq!(
            ask.answered(answer.clone(), local, now),
            ControlStatus::Available
        );
        answer.state = ControlPermission::REVOKED;
        assert_eq!(
            ask.answered(answer.clone(), local, now),
            ControlStatus::Activity { controller: None }
        );
        answer.state = ControlPermission::GRANTED;
        answer.controller = Some(local);
        assert_eq!(
            ask.answered(answer, local, now),
            ControlStatus::Granted {
                allow_shortcuts: false
            }
        );
    }

    fn harness() -> (
        Arc<RemoteControl>,
        Arc<FakeInjector>,
        Arc<FakeWindows>,
        Arc<FakeIdle>,
    ) {
        let injector = Arc::new(FakeInjector::new());
        let windows = Arc::new(FakeWindows::default());
        let idle = Arc::new(FakeIdle::default());
        let control = Arc::new(RemoteControl::new(
            Arc::clone(&injector) as Arc<dyn InputInjector>,
            Arc::clone(&windows) as Arc<dyn WindowJudge>,
            Arc::clone(&idle) as Arc<dyn IdleSource>,
        ));
        control.set_monitor(Some(MonitorRect {
            x: 100,
            y: 200,
            width: 1_000,
            height: 500,
        }));
        (control, injector, windows, idle)
    }

    #[test]
    fn local_input_wins_for_a_second() {
        let (control, injector, _, idle) = harness();
        *lock(&idle.since) = Some(Duration::from_millis(999));
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(report.local_input);
        assert_eq!(report.injected, 0);
        assert!(injector.recorded().is_empty());

        *lock(&idle.since) = Some(LOCAL_INPUT_WINS);
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(!report.local_input);
        assert_eq!(report.injected, 1);
        assert_eq!(injector.recorded().len(), 1);
    }

    #[test]
    fn injected_events_never_pause_but_real_input_does() {
        let (control, injector, _, idle) = harness();
        assert!(control.control_started());
        assert!(idle.is_active());
        idle.injected_event();
        *lock(&idle.since) = Some(Duration::from_secs(5));
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(!report.local_input);
        assert_eq!(report.injected, 1);

        *lock(&idle.since) = Some(LOCAL_INPUT_WINS - Duration::from_millis(1));
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(report.local_input);
        assert_eq!(injector.recorded().len(), 1);

        *lock(&idle.since) = Some(LOCAL_INPUT_WINS);
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(!report.local_input);
        assert_eq!(injector.recorded().len(), 2);

        control.control_ended();
        assert!(!idle.is_active(), "the stop uninstalled the hardware clock");
        assert_eq!(idle.ends.load(std::sync::atomic::Ordering::Acquire), 1);
    }

    #[test]
    fn a_stop_without_a_grant_does_not_end_the_clock() {
        let (control, _, _, idle) = harness();
        control.control_ended();
        assert_eq!(idle.ends.load(std::sync::atomic::Ordering::Acquire), 0);
        assert!(control.control_started());
        control.control_ended();
        assert_eq!(idle.ends.load(std::sync::atomic::Ordering::Acquire), 1);
    }

    #[test]
    fn a_platform_without_a_hardware_clock_refuses_control() {
        let (control, _, _, idle) = harness();
        idle.fail_begin
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(!control.control_started());
        assert!(!idle.is_active());
        control.control_ended();
    }

    #[test]
    fn a_yappers_window_never_takes_remote_input() {
        let (control, injector, windows, _) = harness();
        *lock(&windows.foreground) = true;
        let text = ControlEvent {
            text: BoundedString::new("hi".to_owned()).unwrap(),
            ..event(ControlEvent::TEXT)
        };
        for refused in [
            key_event(ControlEvent::KEY_DOWN, ControlKey::A.0, 0),
            text,
            event(ControlEvent::WHEEL),
        ] {
            let report = control.inject(&[refused], false);
            assert!(report.app_window);
            assert_eq!(report.injected, 0);
        }
        assert!(injector.recorded().is_empty());

        *lock(&windows.foreground) = false;
        *lock(&windows.app_point) = Some((100, 200));
        let report = control.inject(
            &[
                ControlEvent {
                    x: 0,
                    y: 0,
                    ..event(ControlEvent::MOVE)
                },
                ControlEvent {
                    x: 65_535,
                    y: 65_535,
                    ..event(ControlEvent::MOVE)
                },
            ],
            false,
        );
        assert!(report.app_window);
        assert_eq!(report.injected, 0, "the whole batch stops at our window");
        assert!(injector.recorded().is_empty());
    }

    /// Owner report of 2026-12-25: Yappers is in front the moment the sharer pressed Allow, and
    /// every click and move was dropped, so no other window could ever come forward.
    #[test]
    fn a_click_beside_yappers_works_while_yappers_is_in_front() {
        let (control, injector, windows, _) = harness();
        *lock(&windows.foreground) = true;
        let report = control.inject(
            &[
                event(ControlEvent::MOVE),
                key_event(ControlEvent::BUTTON_DOWN, 1, 0),
            ],
            false,
        );
        assert!(!report.app_window);
        assert_eq!(report.injected, 2);
        let report = control.inject(&[key_event(ControlEvent::BUTTON_UP, 1, 0)], false);
        assert_eq!(report.injected, 1);
        // The click brought the other window forward: keys go to it now.
        let key = key_event(ControlEvent::KEY_DOWN, ControlKey::A.0, 0);
        assert!(control.inject(std::slice::from_ref(&key), false).app_window);
        *lock(&windows.foreground) = false;
        assert_eq!(control.inject(&[key], false).injected, 1);
        // A release moves to its point first.
        let kinds: Vec<_> = injector
            .recorded()
            .iter()
            .map(|event| event.event.kind)
            .collect();
        assert_eq!(
            kinds,
            [
                ControlEvent::MOVE,
                ControlEvent::BUTTON_DOWN,
                ControlEvent::MOVE,
                ControlEvent::BUTTON_UP,
                ControlEvent::KEY_DOWN,
            ]
        );
    }

    #[test]
    fn a_blocked_shortcut_is_dropped_unless_the_grant_allows_it() {
        let windows = ControlEvent::META | ControlEvent::SHIFT;
        let win_r = ControlEvent {
            kind: ControlEvent::KEY_DOWN,
            modifiers: windows,
            code: ControlKey::R.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let alt_tab = ControlEvent {
            kind: ControlEvent::KEY_DOWN,
            modifiers: ControlEvent::ALT,
            code: ControlKey::TAB.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let ctrl_esc = ControlEvent {
            kind: ControlEvent::KEY_DOWN,
            modifiers: ControlEvent::CONTROL,
            code: ControlKey::ESCAPE.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let alt_esc = ControlEvent {
            kind: ControlEvent::KEY_DOWN,
            modifiers: ControlEvent::ALT,
            code: ControlKey::ESCAPE.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let alt_shift_esc = ControlEvent {
            modifiers: ControlEvent::ALT | ControlEvent::SHIFT,
            ..alt_esc.clone()
        };
        for blocked in [&win_r, &alt_tab, &ctrl_esc, &alt_esc, &alt_shift_esc] {
            assert!(blocked_shortcut(
                ControlPlatform::Windows,
                blocked,
                0,
                false
            ));
            assert!(!blocked_shortcut(
                ControlPlatform::Windows,
                blocked,
                0,
                true
            ));
        }
        assert!(!blocked_shortcut(
            ControlPlatform::Windows,
            &event(ControlEvent::MOVE),
            0,
            false
        ));

        let cmd_space = ControlEvent {
            modifiers: ControlEvent::META,
            code: ControlKey::SPACE.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let cmd_q = ControlEvent {
            modifiers: ControlEvent::META,
            code: ControlKey::Q.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        assert!(blocked_shortcut(
            ControlPlatform::MacOs,
            &cmd_space,
            0,
            false
        ));
        assert!(blocked_shortcut(ControlPlatform::MacOs, &cmd_q, 0, false));
        assert!(!blocked_shortcut(ControlPlatform::MacOs, &cmd_q, 0, true));
        let super_q = ControlEvent {
            modifiers: ControlEvent::META,
            code: ControlKey::Q.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        assert!(blocked_shortcut(ControlPlatform::Linux, &super_q, 0, false));

        let (control, injector, _, _) = harness();
        let report = control.inject(std::slice::from_ref(&win_r), false);
        assert!(report.blocked_shortcut);
        assert_eq!(report.injected, 0);
        assert!(injector.recorded().is_empty());
        let report = control.inject(&[win_r], true);
        assert!(!report.blocked_shortcut);
        assert_eq!(report.injected, 1);
    }

    #[test]
    fn one_refused_release_never_keeps_the_others_down() {
        let (control, injector, _, _) = harness();
        let key = |code| ControlEvent {
            code,
            ..event(ControlEvent::KEY_DOWN)
        };
        control.inject(
            &[
                key(ControlKey::A.0),
                key(ControlKey::CONTROL.0),
                key(ControlKey::SHIFT.0),
            ],
            false,
        );
        *lock(&injector.refuse_release) = Some(ControlKey::A.0);
        control.release_all();
        let ups = |injector: &FakeInjector, code: u16| {
            injector
                .released()
                .iter()
                .filter(|event| {
                    event.event.kind == ControlEvent::KEY_UP && event.event.code == code
                })
                .count()
        };
        // A's up was refused; Ctrl and Shift still went up.
        assert_eq!(ups(&injector, ControlKey::CONTROL.0), 1);
        assert_eq!(ups(&injector, ControlKey::SHIFT.0), 1);
        // The next stop path retries only what is still down.
        *lock(&injector.refuse_release) = None;
        control.release_all();
        assert_eq!(ups(&injector, ControlKey::A.0), 1);
        assert_eq!(ups(&injector, ControlKey::CONTROL.0), 1);
        assert_eq!(ups(&injector, ControlKey::SHIFT.0), 1);
    }

    #[test]
    fn an_unknown_button_is_never_injected_nor_held() {
        let (control, injector, _, _) = harness();
        let report = control.inject(
            &[ControlEvent {
                code: 9,
                ..event(ControlEvent::BUTTON_DOWN)
            }],
            false,
        );
        assert_eq!(report.injected, 0);
        assert!(injector.recorded().is_empty());
        control.release_all();
        assert!(injector.released().is_empty(), "nothing was held");
    }

    #[test]
    fn a_point_outside_the_monitor_is_clamped_to_its_edge() {
        let monitor = MonitorRect {
            x: 100,
            y: 200,
            width: 1_000,
            height: 500,
        };
        assert_eq!(clamp_to_monitor(-5, -5, monitor), (100, 200));
        assert_eq!(clamp_to_monitor(65_535, 65_535, monitor), (1_099, 699));
        assert_eq!(clamp_to_monitor(70_000, 70_000, monitor), (1_099, 699));
        assert_eq!(clamp_to_monitor(32_767, 32_767, monitor), (599, 449));
        let (control, injector, _, _) = harness();
        control.inject(
            &[ControlEvent {
                x: -1_000,
                y: 90_000,
                ..event(ControlEvent::MOVE)
            }],
            false,
        );
        let injected = injector.recorded();
        assert_eq!((injected[0].x, injected[0].y), (100, 699));
    }

    #[test]
    fn held_keys_and_buttons_release_on_every_path() {
        let (control, injector, _, _) = harness();
        let key = ControlEvent {
            kind: ControlEvent::KEY_DOWN,
            modifiers: ControlEvent::CONTROL,
            code: ControlKey::CONTROL.0,
            ..event(ControlEvent::KEY_DOWN)
        };
        let button = ControlEvent {
            kind: ControlEvent::BUTTON_DOWN,
            code: 1,
            ..event(ControlEvent::BUTTON_DOWN)
        };
        control.inject(&[key, button], false);
        control.release_all();
        let recorded = injector.recorded();
        assert!(recorded.iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::CONTROL.0
        }));
        assert!(
            recorded.iter().any(|event| {
                event.event.kind == ControlEvent::BUTTON_UP && event.event.code == 1
            })
        );
        // Nothing is left to release.
        let releases = recorded
            .iter()
            .filter(|event| {
                matches!(
                    event.event.kind,
                    ControlEvent::KEY_UP | ControlEvent::BUTTON_UP
                )
            })
            .count();
        control.release_all();
        assert_eq!(
            injector
                .recorded()
                .iter()
                .filter(|event| matches!(
                    event.event.kind,
                    ControlEvent::KEY_UP | ControlEvent::BUTTON_UP
                ))
                .count(),
            releases
        );

        // The Drop guard releases too.
        let (control, injector, _, _) = harness();
        control.inject(
            &[ControlEvent {
                kind: ControlEvent::BUTTON_DOWN,
                code: 1,
                ..event(ControlEvent::BUTTON_DOWN)
            }],
            false,
        );
        drop(control);
        assert!(
            injector.recorded().iter().any(|event| {
                event.event.kind == ControlEvent::BUTTON_UP && event.event.code == 1
            })
        );
    }

    fn key_event(kind: u8, code: u16, modifiers: u8) -> ControlEvent {
        ControlEvent {
            kind,
            modifiers,
            x: 0,
            y: 0,
            code,
            text: BoundedString::new(String::new()).unwrap(),
        }
    }

    #[test]
    fn a_tap_in_one_batch_is_released_and_nothing_else_follows_it() {
        let (control, injector, _, _) = harness();
        let report = control.inject(
            &[
                key_event(ControlEvent::BUTTON_DOWN, 1, 0),
                key_event(ControlEvent::MOVE, 0, 0),
                key_event(ControlEvent::BUTTON_UP, 1, 0),
                key_event(ControlEvent::KEY_DOWN, ControlKey::R.0, 0),
            ],
            false,
        );
        assert_eq!(report.injected, 2, "the press and its release");
        let kinds: Vec<_> = injector
            .recorded()
            .iter()
            .map(|event| event.event.kind)
            .collect();
        // A release moves to its safe point first.
        assert_eq!(
            kinds,
            [
                ControlEvent::BUTTON_DOWN,
                ControlEvent::MOVE,
                ControlEvent::BUTTON_UP
            ]
        );

        control.inject(&[key_event(ControlEvent::BUTTON_DOWN, 1, 0)], false);

        let report = control.inject(
            &[
                key_event(ControlEvent::BUTTON_UP, 1, 0),
                key_event(ControlEvent::KEY_DOWN, ControlKey::R.0, 0),
            ],
            false,
        );
        assert_eq!(report.injected, 1, "no key follows the release");
        assert_eq!(
            injector.recorded().last().unwrap().event.kind,
            ControlEvent::BUTTON_UP
        );
    }

    /// Hostile audit of land/c2: a key or text event while the focused window
    /// is on another monitor than the shared one is dropped, and the keys the
    /// controller held are released; a held key's own up still goes out.
    #[test]
    fn a_key_with_focus_off_the_shared_monitor_is_dropped_and_held_keys_release() {
        let (control, injector, windows, _) = harness();
        control.inject(
            &[key_event(
                ControlEvent::KEY_DOWN,
                ControlKey::SHIFT.0,
                ControlEvent::SHIFT,
            )],
            false,
        );
        *lock(&windows.off_monitor) = true;
        for typed in [
            key_event(ControlEvent::KEY_DOWN, ControlKey::A.0, ControlEvent::SHIFT),
            text("hello"),
        ] {
            let report = control.inject(&[typed], false);
            assert!(report.off_monitor);
            assert_eq!(report.injected, 0);
        }
        assert!(!injector.recorded().iter().any(|event| {
            event.event.kind == ControlEvent::TEXT
                || (event.event.kind == ControlEvent::KEY_DOWN
                    && event.event.code == ControlKey::A.0)
        }));
        assert!(injector.released().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
        }));
    }

    /// Review of land/c2: a window judge that cannot place the focused
    /// window injects no key or text.
    #[test]
    fn a_judge_that_cannot_place_focus_injects_no_key() {
        struct Blind;
        impl WindowJudge for Blind {
            fn app_window_at(&self, _x: i32, _y: i32) -> bool {
                false
            }
            fn foreground_is_app(&self) -> bool {
                false
            }
        }
        let injector = Arc::new(FakeInjector::new());
        let control = RemoteControl::new(
            Arc::clone(&injector) as Arc<dyn InputInjector>,
            Arc::new(Blind) as Arc<dyn WindowJudge>,
            Arc::new(FakeIdle::default()) as Arc<dyn IdleSource>,
        );
        control.set_monitor(Some(MonitorRect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        }));
        let report = control.inject(&[text("typed")], false);
        assert!(report.off_monitor);
        assert!(injector.recorded().is_empty());
    }

    /// Hostile audit of land/c2: with shortcuts off, a click on the shell's
    /// taskbar or Start window is dropped; a grant allowing shortcuts clicks it.
    #[test]
    fn a_click_on_the_taskbar_is_dropped_while_shortcuts_are_off() {
        let (control, injector, windows, _) = harness();
        *lock(&windows.shell_point) = Some((1_099, 699));
        let click = ControlEvent {
            x: 65_535,
            y: 65_535,
            ..key_event(ControlEvent::BUTTON_DOWN, 1, 0)
        };
        let report = control.inject(std::slice::from_ref(&click), false);
        assert!(report.shell_window);
        assert!(
            !injector
                .recorded()
                .iter()
                .any(|event| event.event.kind == ControlEvent::BUTTON_DOWN)
        );
        let report = control.inject(&[click], true);
        assert!(!report.shell_window);
        assert_eq!(report.injected, 1);
    }

    #[test]
    fn a_held_ctrl_up_uses_the_release_path_over_yappers() {
        let (control, injector, windows, _) = harness();
        control.inject(
            &[key_event(
                ControlEvent::KEY_DOWN,
                ControlKey::CONTROL.0,
                ControlEvent::CONTROL,
            )],
            false,
        );
        *lock(&windows.foreground) = true;
        let report = control.inject(
            &[key_event(ControlEvent::KEY_UP, ControlKey::CONTROL.0, 0)],
            false,
        );
        assert_eq!(report.injected, 1);
        assert!(injector.released().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::CONTROL.0
        }));
    }

    #[test]
    fn a_held_button_up_over_yappers_releases_at_the_last_safe_point() {
        let (control, injector, windows, _) = harness();
        control.inject(&[key_event(ControlEvent::BUTTON_DOWN, 1, 0)], false);
        *lock(&windows.app_point) = Some((1_099, 699));
        control.inject(
            &[ControlEvent {
                kind: ControlEvent::BUTTON_UP,
                code: 1,
                x: 65_535,
                y: 65_535,
                ..key_event(ControlEvent::BUTTON_UP, 1, 0)
            }],
            false,
        );
        let released = injector.released();
        assert_eq!(released[0].event.kind, ControlEvent::MOVE);
        assert_eq!((released[0].x, released[0].y), (100, 200));
        assert_eq!(released[1].event.kind, ControlEvent::BUTTON_UP);
    }

    #[test]
    fn a_blocked_modifier_is_not_held_and_its_up_is_dropped() {
        let (control, injector, _, _) = harness();
        control.inject(
            &[key_event(ControlEvent::KEY_DOWN, ControlKey::META.0, 0)],
            false,
        );
        let report = control.inject(
            &[key_event(ControlEvent::KEY_UP, ControlKey::META.0, 0)],
            false,
        );
        assert_eq!(report.injected, 0);
        control.release_all();
        assert!(!injector.recorded().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::META.0
        }));
        assert!(!injector.released().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::META.0
        }));
    }

    #[test]
    fn a_local_stop_releases_held_input_and_an_up_is_never_blocked() {
        let (control, injector, windows, idle) = harness();
        control.inject(
            &[
                key_event(
                    ControlEvent::KEY_DOWN,
                    ControlKey::SHIFT.0,
                    ControlEvent::SHIFT,
                ),
                key_event(ControlEvent::BUTTON_DOWN, 1, 0),
            ],
            false,
        );
        *lock(&idle.since) = Some(Duration::ZERO);
        let report = control.inject(&[key_event(ControlEvent::MOVE, 0, 0)], false);
        assert!(report.local_input);
        let recorded = injector.recorded();
        assert!(recorded.iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
        }));
        assert!(
            recorded.iter().any(|event| {
                event.event.kind == ControlEvent::BUTTON_UP && event.event.code == 1
            })
        );

        // A held key's up goes through even while a Yappers window is in
        // front: the release must never be blocked.
        *lock(&idle.since) = Some(Duration::from_secs(5));
        control.inject(
            &[key_event(
                ControlEvent::KEY_DOWN,
                ControlKey::CONTROL.0,
                ControlEvent::CONTROL,
            )],
            false,
        );
        *lock(&windows.foreground) = true;
        let before = injector.recorded().len();
        let report = control.inject(
            &[key_event(ControlEvent::KEY_UP, ControlKey::CONTROL.0, 0)],
            false,
        );
        assert!(!report.app_window);
        assert_eq!(report.injected, 1);
        let recorded = injector.recorded();
        assert_eq!(recorded.len(), before + 1);
        assert_eq!(recorded.last().unwrap().event.kind, ControlEvent::KEY_UP);
    }

    #[test]
    fn separate_key_downs_spell_a_chord_only_with_the_held_byte() {
        let (control, injector, _, _) = harness();
        // Win+R as two events with modifiers = 0 on Windows.
        let meta = key_event(ControlEvent::KEY_DOWN, ControlKey::META.0, 0);
        let r = key_event(ControlEvent::KEY_DOWN, ControlKey::R.0, 0);
        assert!(blocked_shortcut(ControlPlatform::Windows, &meta, 0, false));
        let report = control.inject(&[meta, r], false);
        assert!(report.blocked_shortcut);
        assert_eq!(report.injected, 0);
        assert!(injector.recorded().is_empty());

        // Ctrl+Esc as two events.
        let (control, injector, _, _) = harness();
        let ctrl = key_event(
            ControlEvent::KEY_DOWN,
            ControlKey::CONTROL.0,
            ControlEvent::CONTROL,
        );
        let esc = key_event(ControlEvent::KEY_DOWN, ControlKey::ESCAPE.0, 0);
        let report = control.inject(&[ctrl, esc], false);
        assert!(report.blocked_shortcut);
        assert_eq!(report.injected, 1);
        assert_eq!(injector.recorded().len(), 1);

        // Alt+Tab as two events.
        let (control, injector, _, _) = harness();
        let alt = key_event(ControlEvent::KEY_DOWN, ControlKey::ALT.0, ControlEvent::ALT);
        let tab = key_event(ControlEvent::KEY_DOWN, ControlKey::TAB.0, 0);
        let report = control.inject(&[alt, tab], false);
        assert!(report.blocked_shortcut);
        assert_eq!(report.injected, 1);
        assert_eq!(injector.recorded().len(), 1);

        // macOS Cmd+Q and Linux Super+R as separate key-downs.
        let cmd = key_event(
            ControlEvent::KEY_DOWN,
            ControlKey::META.0,
            ControlEvent::META,
        );
        let q = key_event(ControlEvent::KEY_DOWN, ControlKey::Q.0, 0);
        assert!(blocked_shortcut(
            ControlPlatform::MacOs,
            &q,
            ControlEvent::META,
            false
        ));
        let super_r = key_event(ControlEvent::KEY_DOWN, ControlKey::R.0, 0);
        assert!(blocked_shortcut(
            ControlPlatform::Linux,
            &super_r,
            ControlEvent::META,
            false
        ));
        assert!(!blocked_shortcut(
            ControlPlatform::MacOs,
            &q,
            ControlEvent::META,
            true
        ));
        let _ = cmd;
    }

    #[test]
    fn a_wheel_uses_the_last_pointer_and_never_moves_it() {
        let (control, injector, windows, _) = harness();
        control.inject(
            &[ControlEvent {
                x: 32_767,
                y: 32_767,
                ..event(ControlEvent::MOVE)
            }],
            false,
        );
        // The clamped last point, not the wheel's tick count.
        *lock(&windows.app_point) = Some((599, 449));
        let before = injector.recorded().len();
        let report = control.inject(
            &[ControlEvent {
                kind: ControlEvent::WHEEL,
                x: 3,
                y: 0,
                ..event(ControlEvent::WHEEL)
            }],
            false,
        );
        assert!(report.app_window);
        assert_eq!(report.injected, 0);
        assert_eq!(injector.recorded().len(), before);
    }

    #[test]
    fn a_batch_for_another_grant_is_dropped() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        let id = board.controls().grant_id.unwrap();
        assert!(id != 0);
        assert!(
            board
                .input(viewer, 1, id, 1, &[event(ControlEvent::MOVE)], now)
                .is_some()
        );
        assert_eq!(
            board.input(
                viewer,
                1,
                id.wrapping_add(1),
                2,
                &[event(ControlEvent::MOVE)],
                now
            ),
            None
        );
        // The next grant is a different identity, so a late batch from the
        // old one never acts.
        assert_eq!(board.revoke(viewer, now), Ok(()));
        granted(&mut board, viewer, now + ASK_AGAIN_AFTER);
        let next = board.controls().grant_id.unwrap();
        assert_ne!(next, id);
        assert_eq!(
            board.input(
                viewer,
                1,
                id,
                3,
                &[event(ControlEvent::MOVE)],
                now + ASK_AGAIN_AFTER
            ),
            None
        );
        assert!(
            board
                .input(
                    viewer,
                    1,
                    next,
                    4,
                    &[event(ControlEvent::MOVE)],
                    now + ASK_AGAIN_AFTER
                )
                .is_some()
        );
    }

    #[test]
    fn a_block_is_told_once_per_grant_and_a_skip_logged_once_per_reason() {
        let now = Instant::now();
        let mut board = ControlBoard::default();
        let viewer = peer(1);
        granted(&mut board, viewer, now);
        assert!(board.note_blocked(viewer, ControlBlocked::Elevated));
        assert!(!board.note_blocked(viewer, ControlBlocked::Elevated));
        assert!(board.note_blocked(viewer, ControlBlocked::AppWindow));
        assert!(!board.note_blocked(peer(2), ControlBlocked::AppWindow));
        let ours = InjectReport {
            app_window: true,
            ..InjectReport::default()
        };
        assert!(board.note_skip(viewer, ours));
        let partly = InjectReport {
            injected: 1,
            ..ours
        };
        assert!(!board.note_skip(viewer, partly), "the same reason again");
        let elevated = InjectReport {
            elevated: true,
            ..InjectReport::default()
        };
        assert!(board.note_skip(viewer, elevated));
        assert_eq!(board.revoke(viewer, now), Ok(()));
        granted(&mut board, viewer, now + ASK_AGAIN_AFTER);
        assert!(
            board.note_blocked(viewer, ControlBlocked::Elevated),
            "a new grant tells again"
        );
    }

    #[test]
    fn an_unsolicited_grant_is_ignored() {
        let now = Instant::now();
        let local = peer(1);
        let mut ask = ControlAsk::default();
        let granted = ControlPermission {
            generation: 1,
            state: ControlPermission::GRANTED,
            allow_shortcuts: false,
            controller: Some(local),
            ext: permission_ext(Some(7)),
        };
        assert_eq!(
            ask.answered(granted.clone(), local, now),
            ControlStatus::Activity { controller: None }
        );
        assert!(!ask.controlling());
        assert!(ask.batch(&[event(ControlEvent::MOVE)], now).is_none());

        ask.ask(now).unwrap();
        assert_eq!(
            ask.answered(granted, local, now),
            ControlStatus::Granted {
                allow_shortcuts: false
            }
        );
        assert!(ask.controlling());
    }

    #[test]
    fn a_release_works_while_an_admin_window_is_in_front() {
        let (control, injector, _, _) = harness();
        control.inject(
            &[key_event(
                ControlEvent::KEY_DOWN,
                ControlKey::SHIFT.0,
                ControlEvent::SHIFT,
            )],
            false,
        );
        *lock(&injector.fail) = Some(InjectError::Elevated);
        control.release_all();
        assert!(injector.recorded().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
        }));
    }

    #[test]
    fn inject_and_release_never_overlap() {
        let injector = Arc::new(OverlapInjector::default());
        let control = Arc::new(RemoteControl::new(
            Arc::clone(&injector) as Arc<dyn InputInjector>,
            Arc::new(FakeWindows::default()) as Arc<dyn WindowJudge>,
            Arc::new(FakeIdle::default()) as Arc<dyn IdleSource>,
        ));
        control.set_monitor(Some(MonitorRect {
            x: 0,
            y: 0,
            width: 1_000,
            height: 1_000,
        }));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let control = Arc::clone(&control);
                scope.spawn(move || {
                    for _ in 0..40 {
                        control.inject(&[event(ControlEvent::MOVE)], false);
                    }
                });
            }
            for _ in 0..4 {
                let control = Arc::clone(&control);
                scope.spawn(move || {
                    for _ in 0..40 {
                        control.release_all();
                    }
                });
            }
        });
        assert!(
            !injector
                .overlapped
                .load(std::sync::atomic::Ordering::Acquire),
            "an injection and a release were in the platform at once"
        );
    }

    #[derive(Default)]
    struct OverlapInjector {
        inside: std::sync::atomic::AtomicUsize,
        overlapped: std::sync::atomic::AtomicBool,
    }

    impl OverlapInjector {
        fn enter(&self) {
            use std::sync::atomic::Ordering;
            if self.inside.fetch_add(1, Ordering::AcqRel) > 0 {
                self.overlapped.store(true, Ordering::Release);
            }
            std::thread::sleep(Duration::from_millis(1));
            self.inside.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl InputInjector for OverlapInjector {
        fn availability(&self) -> ControlAvailability {
            ControlAvailability::Ready
        }

        fn platform(&self) -> ControlPlatform {
            ControlPlatform::Windows
        }

        fn inject(&self, _event: &InjectEvent) -> Result<(), InjectError> {
            self.enter();
            Ok(())
        }

        fn release(&self, _event: &InjectEvent) -> Result<(), InjectError> {
            self.enter();
            Ok(())
        }
    }

    #[test]
    fn an_elevated_target_stops_the_batch_and_never_retries() {
        let (control, injector, _, _) = harness();
        control.inject(
            &[ControlEvent {
                kind: ControlEvent::KEY_DOWN,
                code: ControlKey::SHIFT.0,
                ..event(ControlEvent::KEY_DOWN)
            }],
            false,
        );
        *lock(&injector.fail) = Some(InjectError::Elevated);
        let report = control.inject(&[event(ControlEvent::MOVE)], false);
        assert!(report.elevated);
        assert_eq!(report.injected, 0);
        // With the platform refusing, the drop guard retries the release as
        // soon as the platform takes input again.
        *lock(&injector.fail) = None;
        control.release_all();
        assert!(injector.recorded().iter().any(|event| {
            event.event.kind == ControlEvent::KEY_UP && event.event.code == ControlKey::SHIFT.0
        }));
    }

    #[test]
    fn an_unavailable_platform_injects_nothing() {
        for (availability, possible) in [
            (ControlAvailability::Accessibility, true),
            (ControlAvailability::Wayland, false),
            (ControlAvailability::Unverified, false),
            (ControlAvailability::Elevated, false),
            (ControlAvailability::Unsupported, false),
        ] {
            let (control, injector, _, _) = harness();
            *lock(&injector.availability) = availability;
            assert_eq!(control.controllable(), possible);
            let report = control.inject(&[event(ControlEvent::MOVE)], false);
            assert!(report.failed);
            assert!(injector.recorded().is_empty());
        }
        let (control, injector, _, _) = harness();
        *lock(&injector.availability) = ControlAvailability::Unsupported;
        assert!(!control.controllable());
        control.set_monitor(None);
        assert!(!control.controllable());
    }

    #[test]
    fn the_log_names_only_closed_reasons() {
        // The control log takes a closed reason, never an event, text or point.
        for reason in [
            ControlEnd::Released,
            ControlEnd::Revoked,
            ControlEnd::ControllerLeft,
            ControlEnd::Idle,
            ControlEnd::Flood,
            ControlEnd::AppLocked,
            ControlEnd::ChatLocked,
            ControlEnd::ScreenLocked,
            ControlEnd::ShareEnded,
            ControlEnd::Replaced,
            ControlEnd::Hotkey,
            ControlEnd::HookLost,
        ] {
            let word = log_reason(reason);
            assert!(
                !word.is_empty() && word.is_ascii() && word.len() < 20,
                "{word}"
            );
        }
    }

    #[test]
    fn an_unavailable_share_keeps_the_button_away() {
        let now = Instant::now();
        let mut ask = ControlAsk::default();
        assert_eq!(
            ask.answered(
                ControlPermission {
                    generation: 1,
                    state: ControlPermission::UNAVAILABLE,
                    allow_shortcuts: false,
                    controller: None,
                    ext: ControlPermissionExtensions::default(),
                },
                peer(1),
                now
            ),
            ControlStatus::Unavailable
        );
        assert!(ask.ask(now).is_ok());
        assert_eq!(
            ask.answered(
                ControlPermission {
                    generation: 1,
                    state: 0x7f,
                    allow_shortcuts: false,
                    controller: None,
                    ext: ControlPermissionExtensions::default(),
                },
                peer(1),
                now
            ),
            ControlStatus::Unavailable
        );
    }
}
