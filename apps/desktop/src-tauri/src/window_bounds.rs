//! The main window's size limits follow the screen it is on (owner 2026-10-25). Its minimum is
//! `FLOOR`, the smallest size at which every look keeps its desktop layout whole, unless the
//! monitor's work area (the screen less the taskbar or dock) is too small for it: then the minimum
//! is `WORK_AREA_SHARE` of that work area, so the window always fits. The minimum is set at
//! startup and again whenever the window lands on another monitor or its monitor's scale factor
//! or work area changes. A window restored at startup or brought back from the tray is also made
//! no larger than the work area and moved inside it.
//!
//! Windows, macOS and X11 report and take window positions; a Wayland client neither learns nor
//! sets its own position, so there only the sizes apply. `tauri.conf.json` keeps the floor as the
//! window's static minimum, which stands wherever no monitor is known. The link video window
//! (`link_video_window.rs`) keeps its own minimum.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use tauri::{
    App, LogicalSize, Manager, Monitor, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent,
};

use crate::window_lifecycle::MAIN_WINDOW_LABEL;

/// The smallest inner size, in CSS px, at which all six looks keep the desktop layout whole in
/// English and Turkish (preview measurements of 2026-10-25). Narrower, the layout breaks: under
/// 950 px Relay's channel header kicker clips in Turkish, under 930 its voice header wraps, and
/// under the shell's 900 px drawer breakpoint Lens and Night squeeze the Space switcher to a
/// sliver and, in a call, Night pushes the window controls off. Height binds on the nav column
/// in a call: Horizon's channel list keeps 86 px at 640 px, 46 px at 600 and none at 560.
/// `tauri.conf.json`'s `minWidth`/`minHeight` match it.
const FLOOR: LogicalSize<f64> = LogicalSize::new(960.0, 640.0);

/// The minimum never takes more than this share of the monitor's work area on either axis.
const WORK_AREA_SHARE: f64 = 0.9;

/// A monitor's work area, in physical px, and its scale factor.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Screen {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
}

impl Screen {
    /// The monitor's work area, or its whole area where the platform reports no work area;
    /// `None` for a monitor without either, which nothing can be fitted to.
    fn of(monitor: &Monitor) -> Option<Self> {
        let work = monitor.work_area();
        Self::new(work.position, work.size, monitor.scale_factor())
            .or_else(|| Self::new(*monitor.position(), *monitor.size(), monitor.scale_factor()))
    }

    fn new(position: PhysicalPosition<i32>, size: PhysicalSize<u32>, scale: f64) -> Option<Self> {
        (size.width > 0 && size.height > 0).then_some(Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
        })
    }
}

/// The min inner size on `screen`: `floor`, or less on an axis where `WORK_AREA_SHARE` of the
/// work area, less the window's `frame` (its outer size beyond the inner one), is smaller.
fn min_inner_size(
    floor: LogicalSize<f64>,
    screen: &Screen,
    frame: PhysicalSize<u32>,
) -> LogicalSize<f64> {
    let cap = |work: u32, frame: u32| {
        ((f64::from(work) * WORK_AREA_SHARE - f64::from(frame)) / screen.scale)
            .floor()
            .max(1.0)
    };
    LogicalSize::new(
        floor.width.min(cap(screen.width, frame.width)),
        floor.height.min(cap(screen.height, frame.height)),
    )
}

/// Where a fitted window goes, given its outer position now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Placement {
    /// Stays where it is (or where the platform keeps it).
    Leave,
    /// Moves only as far as it takes to lie wholly inside the work area.
    Inside(PhysicalPosition<i32>),
    /// Moves to the middle of the work area.
    Centered(PhysicalPosition<i32>),
}

/// What changes for a window to fit its screen; `None` where nothing has to.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    size: Option<PhysicalSize<u32>>,
    position: Option<PhysicalPosition<i32>>,
}

/// Fits a window of inner size `inner` and the given `frame` to `screen`: no larger than the
/// work area, no smaller than `min` (which `min_inner_size` keeps within it), and placed as
/// `placement` says.
fn fit_window(
    screen: &Screen,
    frame: PhysicalSize<u32>,
    min: LogicalSize<f64>,
    inner: PhysicalSize<u32>,
    placement: Placement,
) -> Fit {
    let max = PhysicalSize::new(
        screen.width.saturating_sub(frame.width).max(1),
        screen.height.saturating_sub(frame.height).max(1),
    );
    let min = min.to_physical::<f64>(screen.scale);
    let axis = |now: u32, min: f64, max: u32| now.clamp((min.ceil() as u32).min(max), max);
    let size = PhysicalSize::new(
        axis(inner.width, min.width, max.width),
        axis(inner.height, min.height, max.height),
    );
    let outer = (
        i64::from(size.width) + i64::from(frame.width),
        i64::from(size.height) + i64::from(frame.height),
    );
    // The outer position's range on one axis: from the work area's start to where the window
    // ends with it (the window never exceeds the work area, frame included).
    let span = |start: i32, extent: u32, outer: i64| {
        let start = i64::from(start);
        (start, start + (i64::from(extent) - outer).max(0))
    };
    let (x_range, y_range) = (
        span(screen.x, screen.width, outer.0),
        span(screen.y, screen.height, outer.1),
    );
    let at = |x: i64, y: i64| PhysicalPosition::new(saturate(x), saturate(y));
    // Tauri's own centring rounds the same way.
    let middle = |(start, end): (i64, i64)| start + (end - start) / 2;
    let position = match placement {
        Placement::Leave => None,
        Placement::Inside(now) => Some((
            now,
            at(
                i64::from(now.x).clamp(x_range.0, x_range.1),
                i64::from(now.y).clamp(y_range.0, y_range.1),
            ),
        )),
        Placement::Centered(now) => Some((now, at(middle(x_range), middle(y_range)))),
    };
    Fit {
        size: (size != inner).then_some(size),
        position: position.and_then(|(now, next)| (next != now).then_some(next)),
    }
}

fn saturate(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// What the main window was last fitted to.
#[derive(Default)]
struct Followed {
    /// The screen the minimum was last set for.
    min_for: Option<Screen>,
    /// The screen the window's size was last fitted to; a maximised, full-screen or minimised
    /// window is fitted once it is back to normal.
    fitted_for: Option<Screen>,
}

#[derive(Default)]
struct WindowBounds {
    followed: Mutex<Followed>,
    /// A follow-up is queued: a burst of move or resize events runs it once.
    queued: AtomicBool,
}

/// Fits the main window to its screen before it is first shown, and follows its screen from
/// then on.
pub(crate) fn install(app: &App) {
    app.manage(WindowBounds::default());
    if crate::runtime_background::enabled() {
        return;
    }
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    // Tauri centred the window on the primary monitor; a window too large for it is centred
    // again at its fitted size.
    fit_to_screen(&window, true);
    let follower = window.clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Moved(_)
                | WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::Focused(true)
        ) {
            queue_follow(&follower);
        }
    });
}

/// Brings a restored window (from the tray, a second launch, a notification) within its screen.
pub(crate) fn fit_restored(window: &WebviewWindow) {
    if crate::runtime_background::enabled() {
        return;
    }
    fit_to_screen(window, false);
}

/// Sets the minimum for the window's screen, makes the window no larger than its work area and,
/// where positions are known, moves it inside (or, with `center`, to the middle of) the area.
fn fit_to_screen(window: &WebviewWindow, center: bool) {
    if crate::runtime_background::enabled() {
        return;
    }
    let Some(screen) = screen_of(window) else {
        return;
    };
    let frame = frame_of(window);
    let min = min_inner_size(FLOOR, &screen, frame);
    let _ = window.set_min_size(Some(min));
    let normal = normal_state(window);
    if let Some(state) = window.try_state::<WindowBounds>() {
        let mut followed = state
            .followed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        followed.min_for = Some(screen);
        followed.fitted_for = normal.then_some(screen);
    }
    if !normal {
        return;
    }
    let placement = match window.outer_position() {
        Ok(now) if positions_known() && center => Placement::Centered(now),
        Ok(now) if positions_known() => Placement::Inside(now),
        _ => Placement::Leave,
    };
    let Ok(inner) = window.inner_size() else {
        return;
    };
    apply(window, fit_window(&screen, frame, min, inner, placement));
}

/// Runs `follow_screen` off the event loop, once per burst of events: resizing the window from
/// inside a window event's handler could raise another window event while Tauri still holds the
/// window's handlers.
fn queue_follow(window: &WebviewWindow) {
    let Some(state) = window.try_state::<WindowBounds>() else {
        return;
    };
    if state.queued.swap(true, Ordering::AcqRel) {
        return;
    }
    let window = window.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(state) = window.try_state::<WindowBounds>() {
            state.queued.store(false, Ordering::Release);
        }
        follow_screen(&window);
    });
}

/// After a move, resize, scale change or focus: on a screen other than the last, sets its
/// minimum and makes a normal window no larger than its work area. The position stays: the
/// person may be dragging the window.
fn follow_screen(window: &WebviewWindow) {
    if crate::runtime_background::enabled() {
        return;
    }
    // A minimised window sits nowhere (Windows parks it at -32000, -32000).
    if window.is_minimized().unwrap_or(true) {
        return;
    }
    let Some(screen) = screen_of(window) else {
        return;
    };
    let Some(state) = window.try_state::<WindowBounds>() else {
        return;
    };
    let normal =
        !window.is_maximized().unwrap_or(false) && !window.is_fullscreen().unwrap_or(false);
    let (set_min, fit) = {
        let mut followed = state
            .followed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let set_min = followed.min_for != Some(screen);
        let fit = normal && followed.fitted_for != Some(screen);
        if set_min {
            followed.min_for = Some(screen);
        }
        if fit {
            followed.fitted_for = Some(screen);
        }
        (set_min, fit)
    };
    if !set_min && !fit {
        return;
    }
    let frame = frame_of(window);
    let min = min_inner_size(FLOOR, &screen, frame);
    if set_min {
        let _ = window.set_min_size(Some(min));
    }
    if fit && let Ok(inner) = window.inner_size() {
        apply(
            window,
            fit_window(&screen, frame, min, inner, Placement::Leave),
        );
    }
}

fn apply(window: &WebviewWindow, fit: Fit) {
    if let Some(size) = fit.size {
        let _ = window.set_size(size);
    }
    if let Some(position) = fit.position {
        let _ = window.set_position(position);
    }
}

/// The monitor the window is on; a hidden window on Linux falls back to the primary monitor,
/// which Wayland may not name, and then to the first one.
fn screen_of(window: &WebviewWindow) -> Option<Screen> {
    let monitor = match window.current_monitor() {
        Ok(Some(monitor)) => Some(monitor),
        _ => window.primary_monitor().ok().flatten().or_else(|| {
            window
                .available_monitors()
                .ok()
                .and_then(|monitors| monitors.into_iter().next())
        }),
    };
    monitor.as_ref().and_then(Screen::of)
}

/// The window's outer size beyond its inner one (none for this undecorated window, so far).
fn frame_of(window: &WebviewWindow) -> PhysicalSize<u32> {
    match (window.outer_size(), window.inner_size()) {
        (Ok(outer), Ok(inner)) => PhysicalSize::new(
            outer.width.saturating_sub(inner.width),
            outer.height.saturating_sub(inner.height),
        ),
        _ => PhysicalSize::new(0, 0),
    }
}

/// Neither maximised, full screen nor minimised: the window's size and position are its own.
fn normal_state(window: &WebviewWindow) -> bool {
    !window.is_maximized().unwrap_or(false)
        && !window.is_fullscreen().unwrap_or(false)
        && !window.is_minimized().unwrap_or(false)
}

/// Whether the window system tells and takes window positions: not under Wayland, which GTK
/// uses when `WAYLAND_DISPLAY` is set unless `GDK_BACKEND` puts X11 first.
#[cfg(target_os = "linux")]
fn positions_known() -> bool {
    let backend = std::env::var("GDK_BACKEND").unwrap_or_default();
    let backend = backend.trim_start();
    if backend.starts_with("x11") {
        return true;
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    !wayland && !backend.starts_with("wayland")
}

#[cfg(not(target_os = "linux"))]
fn positions_known() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_FRAME: PhysicalSize<u32> = PhysicalSize::new(0, 0);

    fn screen(x: i32, y: i32, width: u32, height: u32, scale: f64) -> Screen {
        Screen {
            x,
            y,
            width,
            height,
            scale,
        }
    }

    fn size(width: u32, height: u32) -> PhysicalSize<u32> {
        PhysicalSize::new(width, height)
    }

    fn at(x: i32, y: i32) -> PhysicalPosition<i32> {
        PhysicalPosition::new(x, y)
    }

    #[test]
    fn a_large_screen_keeps_the_floor_and_the_window() {
        let desk = screen(0, 0, 1920, 1040, 1.0);
        let min = min_inner_size(FLOOR, &desk, NO_FRAME);
        assert_eq!(min, FLOOR);
        let fit = fit_window(
            &desk,
            NO_FRAME,
            min,
            size(1060, 720),
            Placement::Inside(at(430, 160)),
        );
        assert_eq!(
            fit,
            Fit {
                size: None,
                position: None
            }
        );
    }

    #[test]
    fn high_dpi_keeps_the_floor_in_css_px() {
        let retina = screen(0, 0, 3840, 2080, 2.0);
        let min = min_inner_size(FLOOR, &retina, NO_FRAME);
        assert_eq!(min, FLOOR);
        // The default 1060x720 CSS px at 2x fits as it is.
        let fit = fit_window(&retina, NO_FRAME, min, size(2120, 1440), Placement::Leave);
        assert_eq!(
            fit,
            Fit {
                size: None,
                position: None
            }
        );
        // A window under the floor grows to it: twice the floor in device px.
        let fit = fit_window(&retina, NO_FRAME, min, size(1200, 800), Placement::Leave);
        let floor_px = size(FLOOR.width as u32 * 2, FLOOR.height as u32 * 2);
        assert_eq!(fit.size, Some(floor_px));
        assert_eq!(fit.position, None);
    }

    #[test]
    fn a_short_laptop_screen_caps_the_height_and_shrinks_the_default_window() {
        // 1920x1080 at 150 % less a 48 px taskbar: 1280x688 CSS px of work area.
        let full_hd = screen(0, 0, 1920, 1032, 1.5);
        let min = min_inner_size(FLOOR, &full_hd, NO_FRAME);
        assert_eq!(min, LogicalSize::new(FLOOR.width, FLOOR.height.min(619.0)));
        // 1366x768 at 125 % less a 48 px taskbar: 1092.8x576 CSS px of work area.
        let laptop = screen(0, 0, 1366, 720, 1.25);
        let min = min_inner_size(FLOOR, &laptop, NO_FRAME);
        assert_eq!(min, LogicalSize::new(FLOOR.width, FLOOR.height.min(518.0)));
        // The default 1060x720 CSS px window is 1325x900 px: too tall, so it shrinks and moves up.
        let fit = fit_window(
            &laptop,
            NO_FRAME,
            min,
            size(1325, 900),
            Placement::Centered(at(20, -90)),
        );
        assert_eq!(fit.size, Some(size(1325, 720)));
        assert_eq!(fit.position, Some(at(20, 0)));
    }

    #[test]
    fn a_work_area_smaller_than_the_floor_caps_the_minimum_to_fit() {
        // A 1024x600 netbook at 100 % with a 40 px taskbar.
        let netbook = screen(0, 0, 1024, 560, 1.0);
        let min = min_inner_size(FLOOR, &netbook, NO_FRAME);
        assert_eq!(
            min,
            LogicalSize::new(FLOOR.width.min(921.0), FLOOR.height.min(504.0))
        );
        assert!(min.height < FLOOR.height);
        // 800x600 at 125 %: 640x456 CSS px of work area, under the floor on both axes.
        let tiny = screen(0, 0, 800, 570, 1.25);
        let min = min_inner_size(FLOOR, &tiny, NO_FRAME);
        assert_eq!(min, LogicalSize::new(576.0, 410.0));
        let fit = fit_window(
            &tiny,
            NO_FRAME,
            min,
            size(1325, 900),
            Placement::Centered(at(0, 0)),
        );
        assert_eq!(fit.size, Some(size(800, 570)));
        assert_eq!(fit.position, None);
        // Whatever the window's size, its minimum always fits inside the work area.
        let min_px = min.to_physical::<f64>(tiny.scale);
        assert!(min_px.width <= f64::from(tiny.width) && min_px.height <= f64::from(tiny.height));
    }

    #[test]
    fn the_frame_counts_against_the_work_area() {
        let decorated = size(16, 39);
        let small = screen(0, 0, 800, 560, 1.0);
        let min = min_inner_size(FLOOR, &small, decorated);
        assert_eq!(min, LogicalSize::new(704.0, 465.0));
        let fit = fit_window(
            &small,
            decorated,
            min,
            size(1060, 720),
            Placement::Inside(at(0, 0)),
        );
        assert_eq!(fit.size, Some(size(784, 521)));
        assert_eq!(fit.position, None);
    }

    #[test]
    fn a_window_off_a_secondary_monitor_moves_back_inside_it() {
        // A secondary monitor left of and above the primary one, at 150 %.
        let left = screen(-2560, -360, 2560, 1400, 1.5);
        let min = min_inner_size(FLOOR, &left, NO_FRAME);
        assert_eq!(min, FLOOR);
        let window = size(1590, 1080);
        // Hanging off its left edge and below its bottom.
        let fit = fit_window(
            &left,
            NO_FRAME,
            min,
            window,
            Placement::Inside(at(-2700, 900)),
        );
        assert_eq!(
            fit,
            Fit {
                size: None,
                position: Some(at(-2560, -40))
            }
        );
        // Already inside: stays.
        let fit = fit_window(
            &left,
            NO_FRAME,
            min,
            window,
            Placement::Inside(at(-2000, -100)),
        );
        assert_eq!(
            fit,
            Fit {
                size: None,
                position: None
            }
        );
        // Centred in that monitor's work area, not the primary's.
        let fit = fit_window(&left, NO_FRAME, min, window, Placement::Centered(at(0, 0)));
        assert_eq!(fit.position, Some(at(-2075, -200)));
        // An odd remainder rounds as Tauri's centring does, so a centred window stays put.
        let odd = size(1599, 1079);
        let tauri_centred = at((2560 - 1599) / 2 - 2560, (1400 - 1079) / 2 - 360);
        assert_eq!(tauri_centred, at(-2080, -200));
        let fit = fit_window(
            &left,
            NO_FRAME,
            min,
            odd,
            Placement::Centered(tauri_centred),
        );
        assert_eq!(
            fit,
            Fit {
                size: None,
                position: None
            }
        );
    }

    #[test]
    fn a_smaller_second_monitor_shrinks_the_window_but_leaves_it_where_it_is() {
        let primary = screen(0, 0, 2560, 1400, 1.0);
        let second = screen(2560, 0, 1280, 984, 1.0);
        let window = size(1800, 1200);
        assert_eq!(
            fit_window(
                &primary,
                NO_FRAME,
                min_inner_size(FLOOR, &primary, NO_FRAME),
                window,
                Placement::Leave
            ),
            Fit {
                size: None,
                position: None
            }
        );
        let fit = fit_window(
            &second,
            NO_FRAME,
            min_inner_size(FLOOR, &second, NO_FRAME),
            window,
            Placement::Leave,
        );
        assert_eq!(
            fit,
            Fit {
                size: Some(size(1280, 984)),
                position: None
            }
        );
    }

    #[test]
    fn an_empty_monitor_is_no_screen_and_a_bad_scale_counts_as_one() {
        assert_eq!(Screen::new(at(0, 0), size(0, 1080), 1.0), None);
        assert_eq!(Screen::new(at(0, 0), size(1920, 0), 1.0), None);
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                Screen::new(at(10, 20), size(1920, 1040), scale),
                Some(screen(10, 20, 1920, 1040, 1.0))
            );
        }
    }

    #[test]
    fn the_static_minimum_is_the_floor() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let main = config["app"]["windows"]
            .as_array()
            .and_then(|windows| {
                windows
                    .iter()
                    .find(|window| window["label"] == MAIN_WINDOW_LABEL)
            })
            .expect("main window");
        assert_eq!(main["minWidth"].as_f64(), Some(FLOOR.width));
        assert_eq!(main["minHeight"].as_f64(), Some(FLOOR.height));
    }
}
