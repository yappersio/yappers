//! The sharer's draw overlay: while at least one viewer may draw on this
//! device's shared screen, a transparent, click-through, always-on-top window
//! covers the shared monitor and shows the strokes, each fading out about
//! three seconds after its last point (`public/draw-overlay.js`).
//!
//! The page drives it: `screen_share_overlay_show` when the first grant goes
//! live, with what the capture shares; `screen_share_overlay_draw` for every
//! stroke batch the share hands it; `screen_share_overlay_hide` when the last
//! grant ends or the share stops. The window
//!
//! - is kept out of screen captures (`content_protected`), so the shared
//!   picture never carries a stroke twice: every viewer draws strokes over
//!   the video itself;
//! - ignores the cursor and never takes focus, so the sharer keeps working;
//! - takes the main window's WebView profile and browser arguments, which
//!   every WebView2 of the process must share;
//! - loads only the app's own static page, which takes strokes by `eval`
//!   from here and holds nothing else.
//!
//! Only a whole monitor is covered: a shared window's bounds move, so a window
//! share keeps the strokes on the viewers' pictures only. Which monitor:
//!
//! - a native capture (Windows) names the captured monitor's place on the
//!   desktop, which picks it exactly, identical monitors included;
//! - a native capture on macOS names its pixel size and scale, which picks
//!   the one monitor of both;
//! - the webview's capture names only its size: the one monitor of that
//!   size, or the only monitor there is.
//!
//! Anything ambiguous shows no overlay. On macOS the window joins every Space
//! and full-screen app at the status-window level; its transparency needs
//! Tauri's `macos-private-api` feature, which this app can use because its
//! Mac build ships notarized outside the Mac App Store. Linux has no capture
//! exclusion: there the overlay may also show in the shared picture, a moment
//! behind each viewer's own copy.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use hub_app::MonitorRect;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::command_error::CommandError;

const LABEL: &str = "draw-overlay";
/// The newest show or hide; a show whose number is no longer current closes
/// the window it built instead of leaving it over the share.
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// The newest control indicator change or close; a control show that is no
/// longer current closes what it built, so no glow or pill outlives a share.
static CONTROL_EPOCH: AtomicU64 = AtomicU64::new(0);
/// Whether the newest control call wants the indicator shown; a superseded
/// show closes what it built only when a close came after it.
static CONTROL_WANTED: AtomicBool = AtomicBool::new(false);
const PAGE: &str = "draw-overlay.html";
/// The most batches one call hands the overlay.
const MAX_BATCHES: usize = 64;
/// The most numbers one batch's points carry: 64 points, x then y.
const MAX_POINT_NUMBERS: usize = 2 * hub_core::limits::DRAW_BATCH_MAX_POINTS;
const MAX_KEY_LEN: usize = 160;

/// What the capture shares, as the page knows it.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverlayTargetInput {
    surface: OverlaySurface,
    width: u32,
    height: u32,
    /// The share is a native capture: the host knows its monitor itself.
    native: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OverlaySurface {
    Monitor,
    Window,
    Unknown,
}

/// One stroke batch for the overlay: `key` names its stroke (drawer and
/// stroke id), `points` is flat, x then y, each `0..=65535`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverlayStroke {
    key: String,
    color: u8,
    width: u8,
    end: bool,
    points: Vec<u16>,
}

impl OverlayStroke {
    fn valid(&self) -> bool {
        !self.key.is_empty()
            && self.key.len() <= MAX_KEY_LEN
            && self
                .key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
            && usize::from(self.color) < hub_core::limits::DRAW_PALETTE_COLORS
            && (1..=hub_core::limits::DRAW_MAX_WIDTH).contains(&self.width)
            && !self.points.is_empty()
            && self.points.len().is_multiple_of(2)
            && self.points.len() <= MAX_POINT_NUMBERS
    }
}

/// A rectangle of the desktop in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// One monitor as the window system lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Screen {
    area: Area,
    /// Its scale in thousandths.
    scale_milli: u32,
}

/// What names the shared monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shared {
    /// The webview's capture: only its size.
    Size(u32, u32),
    /// A native capture: its size, and its place or scale where known.
    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    Native {
        position: Option<(i32, i32)>,
        width: u32,
        height: u32,
        scale_milli: Option<u32>,
    },
}

/// The only item of `items`, or the only screen there is.
fn only(screens: &[Screen], mut items: impl Iterator<Item = Screen>) -> Option<Area> {
    match (items.next(), items.next()) {
        (Some(screen), None) => Some(screen.area),
        (None, None) if screens.len() == 1 => screens.first().map(|screen| screen.area),
        _ => None,
    }
}

/// The area the overlay covers, among `screens` (see the module doc).
fn pick_area(screens: &[Screen], shared: Shared) -> Option<Area> {
    match shared {
        Shared::Size(width, height) => only(
            screens,
            screens
                .iter()
                .copied()
                .filter(|screen| (screen.area.width, screen.area.height) == (width, height)),
        ),
        #[cfg(any(target_os = "macos", target_os = "windows", test))]
        Shared::Native {
            position: Some((x, y)),
            width,
            height,
            ..
        } => Some(
            screens
                .iter()
                .find(|screen| (screen.area.x, screen.area.y) == (x, y))
                .map_or(
                    Area {
                        x,
                        y,
                        width,
                        height,
                    },
                    |screen| screen.area,
                ),
        ),
        #[cfg(any(target_os = "macos", target_os = "windows", test))]
        Shared::Native {
            position: None,
            width,
            height,
            scale_milli,
        } => only(
            screens,
            screens.iter().copied().filter(|screen| {
                (screen.area.width, screen.area.height) == (width, height)
                    && scale_milli.is_none_or(|scale| scale == screen.scale_milli)
            }),
        ),
    }
}

/// What the live share names of its monitor.
fn shared(target: OverlayTargetInput, state: &crate::account_host::Active) -> Option<Shared> {
    if !target.native {
        return Some(Shared::Size(target.width, target.height));
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let bounds = state.screen_share_native_monitor()?;
        Some(Shared::Native {
            position: bounds.position,
            width: bounds.width,
            height: bounds.height,
            scale_milli: bounds.scale_milli,
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = state;
        None
    }
}

/// Shows the overlay over the shared monitor, or moves it there. Answers
/// whether an overlay shows: `false` for a window share, an unknown monitor
/// or a platform without one, where only viewers show the strokes.
#[tauri::command]
pub async fn screen_share_overlay_show(
    app: AppHandle,
    target: OverlayTargetInput,
    state: crate::account_host::Active,
) -> Result<bool, CommandError> {
    let epoch = EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    // The page may ask after the share already ended; nothing to cover then.
    if !state.screen_share_state().shares_screen() {
        close(&app);
        return Ok(false);
    }
    let screens: Vec<Screen> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|monitor| Screen {
            area: Area {
                x: monitor.position().x,
                y: monitor.position().y,
                width: monitor.size().width,
                height: monitor.size().height,
            },
            scale_milli: (monitor.scale_factor() * 1_000.0)
                .round()
                .clamp(1.0, 100_000.0) as u32,
        })
        .collect();
    let area = (target.surface == OverlaySurface::Monitor)
        .then(|| shared(target, &state))
        .flatten()
        .and_then(|shared| pick_area(&screens, shared));
    let Some(area) = area else {
        close_draw(&app);
        return Ok(false);
    };
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => match build_named(&app, LABEL, PAGE, true, None) {
            Some(window) => window,
            None => return Ok(false),
        },
    };
    if EPOCH.load(Ordering::Acquire) != epoch {
        close_draw(&app);
        return Ok(false);
    }
    let placed = window
        .set_position(tauri::PhysicalPosition::new(area.x, area.y))
        .is_ok()
        && window
            .set_size(tauri::PhysicalSize::new(area.width, area.height))
            .is_ok()
        && window.set_ignore_cursor_events(true).is_ok()
        && window.show().is_ok();
    #[cfg(target_os = "macos")]
    if placed {
        macos::over_every_space(&window);
    }
    if !placed || EPOCH.load(Ordering::Acquire) != epoch {
        close_draw(&app);
        return Ok(false);
    }
    Ok(true)
}

/// Closes the draw overlay, if it shows. Drawing ending never touches the
/// control glow or the Stop pill: control may still be live.
#[tauri::command]
pub async fn screen_share_overlay_hide(app: AppHandle) {
    close_draw(&app);
}

/// Hands the overlay stroke batches to draw; nothing while it is closed.
#[tauri::command]
pub fn screen_share_overlay_draw(
    app: AppHandle,
    strokes: Vec<OverlayStroke>,
) -> Result<(), CommandError> {
    let Some(window) = app.get_webview_window(LABEL) else {
        return Ok(());
    };
    let strokes: Vec<_> = strokes
        .into_iter()
        .take(MAX_BATCHES)
        .filter(OverlayStroke::valid)
        .collect();
    if strokes.is_empty() {
        return Ok(());
    }
    if let Ok(json) = serde_json::to_string(&strokes) {
        let _ = window.eval(format!("window.yappersDraw && window.yappersDraw({json});"));
    }
    Ok(())
}

/// Closes the overlay windows the host owns: the page asks, and so does the
/// host when the screen publication ends. A show still building sees this
/// epoch and closes what it opened.
pub(crate) fn close(app: &AppHandle) {
    close_draw(app);
    close_control(app);
}

/// The windows the draw overlay owns; drawing ending closes only these.
const DRAW_LABELS: [&str; 1] = [LABEL];
/// The windows remote control owns.
const CONTROL_LABELS: [&str; 2] = [CONTROL_LABEL, PILL_LABEL];

/// Closes the draw overlay only.
fn close_draw(app: &AppHandle) {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    for label in DRAW_LABELS {
        close_window(app, label);
    }
}

/// The control glow's window: over the controlled monitor, click-through and
/// capture-excluded.
const CONTROL_LABEL: &str = "control-glow";
/// The Stop pill: the one clickable part, a small window in the monitor's
/// corner.
const PILL_LABEL: &str = "control-pill";
const CONTROL_PAGE: &str = "control-overlay.html";
const PILL_PAGE: &str = "control-pill.html";
/// The pill's size and its margin from the monitor's corner, in physical
/// pixels.
const PILL_WIDTH: u32 = 300;
const PILL_HEIGHT: u32 = 52;
const PILL_MARGIN: i32 = 24;
const MAX_NAME_LEN: usize = 80;

/// One coloured glow state for the control overlay.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ControlGlow {
    name: String,
    color: String,
    stop: String,
    label: String,
}

/// What the control indicator shows: the controller's name, the pill's stop
/// label and the full "X is controlling" line, and whether the glow is on.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlIndicatorInput {
    name: String,
    glow: bool,
    color: String,
    stop: String,
    label: String,
}

/// Shows the controlled monitor's glow and the Stop pill, moves them to
/// `area`, or closes them. `glow` off keeps the pill; the pill cannot be
/// removed while control is active.
#[tauri::command]
pub async fn screen_share_overlay_control(
    app: AppHandle,
    target: OverlayTargetInput,
    active: bool,
    indicator: ControlIndicatorInput,
    state: crate::account_host::Active,
) -> Result<(), CommandError> {
    // A call racing the share's end never opens an indicator after it.
    if !active || !state.screen_share_state().shares_screen() {
        close_control(&app);
        return Ok(());
    }
    CONTROL_WANTED.store(true, Ordering::Release);
    let epoch = CONTROL_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let Some(area) = monitor_area(&app, target, &state) else {
        // The page calls this only while a monitor share runs; a late call
        // after it ended closes anything left.
        close_control(&app);
        return Ok(());
    };
    let name: String = indicator.name.chars().take(MAX_NAME_LEN).collect();
    let stop: String = indicator.stop.chars().take(MAX_NAME_LEN).collect();
    let label: String = indicator.label.chars().take(MAX_NAME_LEN * 2).collect();
    let color = safe_color(&indicator.color);
    let glow = indicator.glow;
    let state_json = serde_json::to_string(&ControlGlow {
        name,
        color,
        stop,
        label,
    })
    .ok();
    // A window built now reads its state before its own script runs, so the
    // first pill never shows a blank name while `eval` races the page load.
    let initial = state_json.as_deref().map(initial_state_script);
    if glow {
        let window = match app.get_webview_window(CONTROL_LABEL) {
            Some(window) => window,
            None => {
                match build_named(&app, CONTROL_LABEL, CONTROL_PAGE, true, initial.as_deref()) {
                    Some(window) => window,
                    None => return Ok(()),
                }
            }
        };
        if superseded(&app, epoch) {
            return Ok(());
        }
        let _ = window.set_position(tauri::PhysicalPosition::new(area.x, area.y));
        let _ = window.set_size(tauri::PhysicalSize::new(area.width, area.height));
        let _ = window.set_ignore_cursor_events(true);
        let _ = window.show();
        if let Some(json) = &state_json {
            let _ = window.eval(format!(
                "window.yappersControl && window.yappersControl({json});"
            ));
        }
    } else {
        close_window(&app, CONTROL_LABEL);
    }
    let pill = match app.get_webview_window(PILL_LABEL) {
        Some(window) => window,
        None => match build_named(&app, PILL_LABEL, PILL_PAGE, false, initial.as_deref()) {
            Some(window) => window,
            None => return Ok(()),
        },
    };
    if superseded(&app, epoch) {
        return Ok(());
    }
    let _ = pill.set_position(tauri::PhysicalPosition::new(
        area.x + i32::try_from(area.width).unwrap_or(0)
            - i32::try_from(PILL_WIDTH).unwrap_or(0)
            - PILL_MARGIN,
        area.y + PILL_MARGIN,
    ));
    let _ = pill.set_size(tauri::PhysicalSize::new(PILL_WIDTH, PILL_HEIGHT));
    let _ = pill.show();
    if let Some(json) = &state_json {
        let _ = pill.eval(format!("window.yappersPill && window.yappersPill({json});"));
    }
    Ok(())
}

/// The script a new glow or pill window runs before its page: the state its
/// page script applies on load. `json` is serde's output of [`ControlGlow`].
fn initial_state_script(json: &str) -> String {
    format!("window.__yappersOverlayState = {json};")
}

/// Whether a newer control call replaced the one numbered `epoch`. A newer
/// show owns the windows; a newer close means nothing this call built may
/// stay.
fn superseded(app: &AppHandle, epoch: u64) -> bool {
    if CONTROL_EPOCH.load(Ordering::Acquire) == epoch {
        return false;
    }
    if !CONTROL_WANTED.load(Ordering::Acquire) {
        for label in CONTROL_LABELS {
            close_window(app, label);
        }
    }
    true
}

/// Closes the control glow and the Stop pill.
pub(crate) fn close_control(app: &AppHandle) {
    CONTROL_WANTED.store(false, Ordering::Release);
    CONTROL_EPOCH.fetch_add(1, Ordering::AcqRel);
    for label in CONTROL_LABELS {
        close_window(app, label);
    }
}

fn close_window(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        #[cfg(target_os = "macos")]
        unregister_overlay_number(&window);
        let _ = window.destroy();
    }
}

/// The captured monitor's real bounds, for remote control. `None` for a
/// window share, an unknown monitor or a platform without one.
#[must_use]
pub(crate) fn control_monitor(
    target: OverlayTargetInput,
    state: &crate::account_host::Active,
    app: &AppHandle,
) -> Option<MonitorRect> {
    let screen = monitor_screen(app, target, state)?;
    // macOS posts and hit-tests in global points; Windows and X11 in
    // physical pixels.
    #[cfg(target_os = "macos")]
    {
        Some(logical_rect(screen.area, screen.scale_milli))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let area = screen.area;
        Some(MonitorRect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        })
    }
}

/// A monitor's physical rectangle in logical points, as macOS's
/// `CGEvent`/`CGWindowList` coordinates name it: Quartz global display
/// coordinates, origin at the main display's top-left, y growing down (the
/// monitor position is that origin times the monitor's own scale).
#[cfg(any(target_os = "macos", test))]
fn logical_rect(area: Area, scale_milli: u32) -> MonitorRect {
    let scale = i64::from(scale_milli.max(1));
    let down = |value: i64| value * 1_000 / scale;
    MonitorRect {
        x: i32::try_from(down(i64::from(area.x))).unwrap_or(0),
        y: i32::try_from(down(i64::from(area.y))).unwrap_or(0),
        width: u32::try_from(down(i64::from(area.width))).unwrap_or(0),
        height: u32::try_from(down(i64::from(area.height))).unwrap_or(0),
    }
}

fn monitor_area(
    app: &AppHandle,
    target: OverlayTargetInput,
    state: &crate::account_host::Active,
) -> Option<Area> {
    monitor_screen(app, target, state).map(|screen| screen.area)
}

fn monitor_screen(
    app: &AppHandle,
    target: OverlayTargetInput,
    state: &crate::account_host::Active,
) -> Option<Screen> {
    if target.surface != OverlaySurface::Monitor {
        return None;
    }
    let shared = shared(target, state)?;
    let screens: Vec<Screen> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|monitor| Screen {
            area: Area {
                x: monitor.position().x,
                y: monitor.position().y,
                width: monitor.size().width,
                height: monitor.size().height,
            },
            scale_milli: (monitor.scale_factor() * 1_000.0)
                .round()
                .clamp(1.0, 100_000.0) as u32,
        })
        .collect();
    let area = pick_area(&screens, shared)?;
    screens.into_iter().find(|screen| screen.area == area)
}

fn safe_color(color: &str) -> String {
    let trimmed = color.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        trimmed.to_owned()
    } else {
        "#ffffff".to_owned()
    }
}

/// A hidden overlay window, built from the main window's configuration so it
/// shares its WebView profile and browser arguments.
fn build_named(
    app: &AppHandle,
    label: &str,
    page: &str,
    _interactive: bool,
    initial: Option<&str>,
) -> Option<tauri::WebviewWindow> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == crate::window_lifecycle::MAIN_WINDOW_LABEL)?
        .clone();
    config.label = label.to_owned();
    config.url = tauri::WebviewUrl::App(page.into());
    config.title = String::new();
    config.center = false;
    config.x = None;
    config.y = None;
    config.min_width = None;
    config.min_height = None;
    config.max_width = None;
    config.max_height = None;
    config.resizable = false;
    config.maximizable = false;
    config.minimizable = false;
    config.closable = false;
    config.decorations = false;
    config.visible = false;
    config.focus = false;
    config.focusable = false;
    config.transparent = true;
    config.shadow = false;
    config.always_on_top = true;
    config.skip_taskbar = true;
    // Out of every capture: Windows' WDA_EXCLUDEFROMCAPTURE, macOS's
    // NSWindowSharingNone.
    config.content_protected = true;
    config.visible_on_all_workspaces = true;
    config.background_color = None;
    config.drag_drop_enabled = false;
    config.devtools = Some(false);
    let mut builder = tauri::WebviewWindowBuilder::from_config(app, &config).ok()?;
    if let Some(script) = initial {
        builder = builder.initialization_script(script);
    }
    let window = builder
        .build()
        .inspect_err(|error| tracing::warn!(?error, "screen share: the draw overlay did not open"))
        .ok()?;
    #[cfg(target_os = "macos")]
    if matches!(label, "control-glow" | "control-pill") {
        register_overlay_number(&window);
    }
    Some(window)
}

/// The macOS point guard skips exactly Yappers's own overlay windows.
#[cfg(target_os = "macos")]
fn unregister_overlay_number(window: &tauri::WebviewWindow) {
    if let Ok(ns_window) = window.ns_window() {
        // SAFETY: Tauri returns the window's NSWindow; the number is read
        // before destroy.
        let number = unsafe {
            let window = &*(ns_window as *const objc2_app_kit::NSWindow);
            window.windowNumber()
        };
        let Ok(number) = i64::try_from(number) else {
            return;
        };
        crate::screen_share_control::unregister_overlay_window_number(number);
    }
}

#[cfg(target_os = "macos")]
fn register_overlay_number(window: &tauri::WebviewWindow) {
    let Ok(ns_window) = window.ns_window() else {
        return;
    };
    // SAFETY: Tauri returns the window's NSWindow on the main thread; the
    // number is read and copied immediately.
    let number = unsafe {
        let window = &*(ns_window as *const objc2_app_kit::NSWindow);
        window.windowNumber()
    };
    let Ok(number) = i64::try_from(number) else {
        return;
    };
    crate::screen_share_control::register_overlay_window_number(number);
}

/// macOS: the overlay over every Space and full-screen app.
#[cfg(target_os = "macos")]
mod macos {
    use objc2::{msg_send, runtime::AnyObject};

    /// `NSWindowCollectionBehaviorCanJoinAllSpaces | Stationary |
    /// IgnoresCycle | FullScreenAuxiliary`.
    const BEHAVIOR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
    /// `NSStatusWindowLevel`: above a full-screen app's window.
    const LEVEL: isize = 25;

    pub(super) fn over_every_space(window: &tauri::WebviewWindow) {
        let Ok(ns_window) = window.ns_window() else {
            return;
        };
        // A raw pointer is not `Send`; its address crosses to the main thread.
        let address = ns_window as usize;
        let _ = window.run_on_main_thread(move || {
            // SAFETY: `address` is the overlay's live NSWindow, used on the
            // main thread while the window stands; both setters take plain
            // integers.
            unsafe {
                let ns_window = &*(address as *const AnyObject);
                let _: () = msg_send![ns_window, setCollectionBehavior: BEHAVIOR];
                let _: () = msg_send![ns_window, setLevel: LEVEL];
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: i32, width: u32, height: u32, scale_milli: u32) -> Screen {
        Screen {
            area: Area {
                x,
                y: 0,
                width,
                height,
            },
            scale_milli,
        }
    }

    #[test]
    fn a_page_capture_names_the_only_monitor_of_its_size() {
        let screens = [
            screen(0, 2_560, 1_440, 1_000),
            screen(2_560, 1_920, 1_080, 1_000),
        ];
        assert_eq!(
            pick_area(&screens, Shared::Size(1_920, 1_080)),
            Some(screens[1].area)
        );
        // Two monitors of that size, or none of it: no overlay.
        let twins = [
            screen(0, 1_920, 1_080, 1_000),
            screen(1_920, 1_920, 1_080, 1_000),
        ];
        assert_eq!(pick_area(&twins, Shared::Size(1_920, 1_080)), None);
        assert_eq!(pick_area(&screens, Shared::Size(1_280, 720)), None);
        // One monitor is the shared one, whatever size the capture scaled to.
        let one = [screen(0, 3_840, 2_160, 1_500)];
        assert_eq!(
            pick_area(&one, Shared::Size(1_920, 1_080)),
            Some(one[0].area)
        );
        assert_eq!(pick_area(&[], Shared::Size(1_920, 1_080)), None);
    }

    #[test]
    fn a_native_capture_names_its_monitor_among_identical_ones() {
        let twins = [
            screen(0, 1_920, 1_080, 1_000),
            screen(1_920, 1_920, 1_080, 1_000),
        ];
        let native = |x| Shared::Native {
            position: Some((x, 0)),
            width: 1_920,
            height: 1_080,
            scale_milli: None,
        };
        assert_eq!(pick_area(&twins, native(1_920)), Some(twins[1].area));
        assert_eq!(pick_area(&twins, native(0)), Some(twins[0].area));
        // A monitor the window system does not list is covered by its own
        // bounds.
        assert_eq!(
            pick_area(&twins, native(-1_920)),
            Some(Area {
                x: -1_920,
                y: 0,
                width: 1_920,
                height: 1_080
            })
        );
        // macOS: size and scale tell a Retina monitor from a plain one of
        // the same pixel size.
        let mixed = [
            screen(0, 2_880, 1_800, 2_000),
            screen(2_880, 2_880, 1_800, 1_000),
        ];
        let scaled = |scale| Shared::Native {
            position: None,
            width: 2_880,
            height: 1_800,
            scale_milli: Some(scale),
        };
        assert_eq!(pick_area(&mixed, scaled(1_000)), Some(mixed[1].area));
        assert_eq!(pick_area(&mixed, scaled(2_000)), Some(mixed[0].area));
        let same = [
            screen(0, 2_880, 1_800, 2_000),
            screen(2_880, 2_880, 1_800, 2_000),
        ];
        assert_eq!(pick_area(&same, scaled(2_000)), None);
    }

    #[test]
    fn only_a_plain_hex_colour_reaches_the_control_glow() {
        assert_eq!(safe_color("#ffc857"), "#ffc857");
        assert_eq!(safe_color(" #AABBCC "), "#AABBCC");
        for bad in ["red", "#fff", "#gggggg", "rgb(1,2,3)", "#123456;alert(1)"] {
            assert_eq!(safe_color(bad), "#ffffff", "{bad}");
        }
    }

    #[test]
    fn ending_drawing_never_closes_the_control_indicator() {
        assert_eq!(DRAW_LABELS, ["draw-overlay"]);
        assert_eq!(CONTROL_LABELS, ["control-glow", "control-pill"]);
        for label in CONTROL_LABELS {
            assert!(!DRAW_LABELS.contains(&label), "{label}");
        }
    }

    #[test]
    fn a_retina_monitor_maps_to_logical_points() {
        let area = Area {
            x: 2_880,
            y: 0,
            width: 2_880,
            height: 1_800,
        };
        let logical = logical_rect(area, 2_000);
        assert_eq!(
            logical,
            MonitorRect {
                x: 1_440,
                y: 0,
                width: 1_440,
                height: 900,
            }
        );
        assert_eq!(logical_rect(area, 1_000).width, 2_880);
    }

    #[test]
    fn a_new_indicator_window_reads_its_state_before_its_page_runs() {
        let script = initial_state_script(r#"{"name":"Ada"}"#);
        assert_eq!(script, r#"window.__yappersOverlayState = {"name":"Ada"};"#);
        for page in [
            include_str!("../../public/control-pill.js"),
            include_str!("../../public/control-overlay.js"),
        ] {
            assert!(page.contains("window.__yappersOverlayState"));
        }
    }

    #[test]
    fn the_overlay_capability_allows_only_the_stop_command() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/overlays.json"))
                .expect("the overlay capability is JSON");
        // Only the pill invokes anything; the draw overlay and the glow get
        // no IPC at all.
        assert_eq!(capability["windows"], serde_json::json!(["control-pill"]));
        assert_eq!(
            capability["permissions"],
            serde_json::json!(["allow-screen-share-stop-control"])
        );
    }

    #[test]
    fn only_a_bounded_stroke_with_a_plain_key_reaches_the_overlay() {
        let good = OverlayStroke {
            key: "acc:dev:7".to_owned(),
            color: 7,
            width: 4,
            end: false,
            points: vec![0, 0, 65_535, 65_535],
        };
        assert!(good.valid());
        for bad in [
            OverlayStroke {
                key: "a\");alert(1);(\"".to_owned(),
                ..good.clone()
            },
            OverlayStroke {
                key: String::new(),
                ..good.clone()
            },
            OverlayStroke {
                color: 8,
                ..good.clone()
            },
            OverlayStroke {
                width: 0,
                ..good.clone()
            },
            OverlayStroke {
                points: vec![1, 2, 3],
                ..good.clone()
            },
            OverlayStroke {
                points: vec![0; MAX_POINT_NUMBERS + 2],
                ..good.clone()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
    }
}
