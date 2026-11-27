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
//! Only a whole monitor is covered: a shared window's bounds move and are not
//! known to the webview's capture, so a window share keeps the strokes on the
//! viewers' pictures only. A monitor is picked by the capture's size; with
//! several monitors of that size, or none, there is no overlay. macOS shows
//! none: a transparent window there needs Tauri's private-API feature.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::commands::CommandError;

const LABEL: &str = "draw-overlay";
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

/// The monitor a capture of `width` x `height` pixels shares, among
/// `monitors` (their physical sizes): the only one of that size, or the only
/// monitor there is.
fn pick_monitor(monitors: &[(u32, u32)], width: u32, height: u32) -> Option<usize> {
    let mut sized = monitors
        .iter()
        .enumerate()
        .filter(|(_, size)| **size == (width, height));
    match (sized.next(), sized.next()) {
        (Some((index, _)), None) => Some(index),
        (None, None) if monitors.len() == 1 => Some(0),
        _ => None,
    }
}

/// Shows the overlay over the shared monitor, or moves it there. Answers
/// whether an overlay shows: `false` for a window share, an unknown monitor
/// or a platform without one, where only viewers show the strokes.
#[tauri::command]
pub async fn screen_share_overlay_show(
    app: AppHandle,
    target: OverlayTargetInput,
) -> Result<bool, CommandError> {
    if cfg!(target_os = "macos") || target.surface != OverlaySurface::Monitor {
        close(&app);
        return Ok(false);
    }
    let monitors = app.available_monitors().unwrap_or_default();
    let sizes: Vec<(u32, u32)> = monitors
        .iter()
        .map(|monitor| (monitor.size().width, monitor.size().height))
        .collect();
    let Some(monitor) =
        pick_monitor(&sizes, target.width, target.height).and_then(|index| monitors.get(index))
    else {
        close(&app);
        return Ok(false);
    };
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => match build(&app) {
            Some(window) => window,
            None => return Ok(false),
        },
    };
    let placed = window.set_position(*monitor.position()).is_ok()
        && window.set_size(*monitor.size()).is_ok()
        && window.set_ignore_cursor_events(true).is_ok()
        && window.show().is_ok();
    if !placed {
        close(&app);
    }
    Ok(placed)
}

/// Closes the overlay, if it shows.
#[tauri::command]
pub async fn screen_share_overlay_hide(app: AppHandle) {
    close(&app);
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

fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

/// A hidden overlay window, built from the main window's configuration so it
/// shares its WebView profile and browser arguments.
fn build(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == crate::window_lifecycle::MAIN_WINDOW_LABEL)?
        .clone();
    config.label = LABEL.to_owned();
    config.url = tauri::WebviewUrl::App(PAGE.into());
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
    config.content_protected = true;
    config.background_color = None;
    config.drag_drop_enabled = false;
    config.devtools = Some(false);
    tauri::WebviewWindowBuilder::from_config(app, &config)
        .ok()?
        .build()
        .inspect_err(|error| tracing::warn!(?error, "screen share: the draw overlay did not open"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_monitor_is_the_only_one_of_the_captures_size() {
        let monitors = [(2_560, 1_440), (1_920, 1_080)];
        assert_eq!(pick_monitor(&monitors, 1_920, 1_080), Some(1));
        assert_eq!(pick_monitor(&monitors, 2_560, 1_440), Some(0));
        // Two monitors of that size, or none of it: no overlay.
        assert_eq!(
            pick_monitor(&[(1_920, 1_080), (1_920, 1_080)], 1_920, 1_080),
            None
        );
        assert_eq!(pick_monitor(&monitors, 1_280, 720), None);
        // One monitor is the shared one, whatever size the capture scaled to.
        assert_eq!(pick_monitor(&[(3_840, 2_160)], 1_920, 1_080), Some(0));
        assert_eq!(pick_monitor(&[], 1_920, 1_080), None);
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
