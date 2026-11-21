//! Which way a shared window is captured, frame by frame (pure; the platform
//! side measures the geometry).
//!
//! - **Crop:** the window's monitor through Desktop Duplication, cropped to
//!   the window's client area. It is what the person sees, so a game that
//!   presents with a flip-model swap chain (independent flip, which window
//!   capture follows badly) is as smooth as a whole-screen share. It is only
//!   right while nothing covers the window: anything over it would be shared.
//! - **Window:** Windows Graphics Capture of the window itself, which shows
//!   the window even when it is covered or partly off-screen.
//!
//! The crop is used whenever the window is visible, not minimized, wholly on
//! one unrotated monitor and covered by nothing; otherwise the window
//! capture. A window that gets covered leaves the crop at once, so another
//! app's window is never shared; it comes back to the crop only after
//! [`CROP_SETTLE_MS`] of being clear, so a passing tooltip or toast does not
//! flip the capture back and forth.

/// How long the window must stay clear before the crop is used again.
pub(crate) const CROP_SETTLE_MS: u64 = 500;

/// A rectangle in pixels, right and bottom exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl Rect {
    pub(crate) const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub(crate) const fn width(self) -> i32 {
        self.right - self.left
    }

    pub(crate) const fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// Whether `other` lies wholly inside this one.
    pub(crate) const fn contains(self, other: Self) -> bool {
        other.left >= self.left
            && other.top >= self.top
            && other.right <= self.right
            && other.bottom <= self.bottom
    }

    /// Whether the two share any pixel.
    pub(crate) const fn overlaps(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// This rectangle seen from `origin`'s top-left corner.
    pub(crate) const fn relative_to(self, origin: Self) -> Self {
        Self::new(
            self.left - origin.left,
            self.top - origin.top,
            self.right - origin.left,
            self.bottom - origin.top,
        )
    }

    /// This rectangle cut to `bounds`.
    pub(crate) fn clamped(self, bounds: Self) -> Self {
        Self::new(
            self.left.clamp(bounds.left, bounds.right),
            self.top.clamp(bounds.top, bounds.bottom),
            self.right.clamp(bounds.left, bounds.right),
            self.bottom.clamp(bounds.top, bounds.bottom),
        )
    }
}

/// One monitor, in desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Monitor {
    /// The output's index on its adapter, as Desktop Duplication counts them.
    pub(crate) output: u32,
    pub(crate) adapter: u32,
    pub(crate) desktop: Rect,
    /// A rotated monitor's duplicated image is not upright: no crop.
    pub(crate) rotated: bool,
}

/// What the platform measured of the shared window this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowGeometry {
    /// The client area, in desktop coordinates.
    pub(crate) client: Rect,
    /// The window's visible frame (DWM's extended frame bounds), in desktop
    /// coordinates: what window capture delivers.
    pub(crate) frame: Rect,
    pub(crate) minimized: bool,
    /// Another window lies over the client area.
    pub(crate) covered: bool,
}

/// How this frame is captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// `monitor`'s duplicated image, cropped to `rect` (monitor-relative).
    Crop { monitor: Monitor, rect: Rect },
    /// The window's own capture, cropped to its client area (`rect`,
    /// relative to the window's frame).
    Window { rect: Rect },
}

/// The monitor that holds all of `client`, where it can be cropped from.
pub(crate) fn crop_monitor(client: Rect, monitors: &[Monitor]) -> Option<Monitor> {
    monitors
        .iter()
        .copied()
        .find(|monitor| !monitor.rotated && monitor.desktop.contains(client))
}

/// `rect` with even sides, shrunk at its right and bottom edges: a 4:2:0
/// picture has no odd side.
pub(crate) fn even(rect: Rect) -> Rect {
    Rect::new(
        rect.left,
        rect.top,
        rect.left + (rect.width().max(0) & !1),
        rect.top + (rect.height().max(0) & !1),
    )
}

/// Chooses the way of each frame (see the module doc).
#[derive(Debug, Default)]
pub(crate) struct WaySelector {
    /// Since when the crop has been possible without a break, in ms.
    clear_since: Option<u64>,
    cropping: bool,
}

impl WaySelector {
    /// The way of the frame at `now_ms` for a window at `geometry`, among
    /// `monitors`; `None` when there is nothing to capture (minimized, or no
    /// client area), where the last picture stays.
    pub(crate) fn way(
        &mut self,
        geometry: WindowGeometry,
        monitors: &[Monitor],
        now_ms: u64,
    ) -> Option<Way> {
        if geometry.minimized || geometry.client.is_empty() {
            self.clear_since = None;
            self.cropping = false;
            return None;
        }
        let monitor = (!geometry.covered)
            .then(|| crop_monitor(geometry.client, monitors))
            .flatten();
        match monitor {
            Some(monitor) => {
                let since = *self.clear_since.get_or_insert(now_ms);
                if !self.cropping && now_ms.saturating_sub(since) >= CROP_SETTLE_MS {
                    self.cropping = true;
                }
                if self.cropping {
                    return Some(Way::Crop {
                        monitor,
                        rect: even(geometry.client.relative_to(monitor.desktop)),
                    });
                }
            }
            None => {
                self.clear_since = None;
                self.cropping = false;
            }
        }
        let frame = geometry.frame;
        let rect = geometry.client.clamped(frame).relative_to(frame);
        (!rect.is_empty()).then_some(Way::Window { rect: even(rect) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Monitor = Monitor {
        output: 0,
        adapter: 0,
        desktop: Rect::new(0, 0, 2560, 1440),
        rotated: false,
    };
    const RIGHT: Monitor = Monitor {
        output: 1,
        adapter: 0,
        desktop: Rect::new(2560, 0, 4480, 1080),
        rotated: false,
    };

    fn window(client: Rect) -> WindowGeometry {
        WindowGeometry {
            client,
            frame: Rect::new(
                client.left - 8,
                client.top - 31,
                client.right + 8,
                client.bottom + 8,
            ),
            minimized: false,
            covered: false,
        }
    }

    #[test]
    fn a_clear_window_on_one_monitor_is_cropped_once_it_settled() {
        let mut selector = WaySelector::default();
        let geometry = window(Rect::new(100, 200, 1381, 921));
        assert!(matches!(
            selector.way(geometry, &[LEFT, RIGHT], 0),
            Some(Way::Window { .. })
        ));
        assert!(matches!(
            selector.way(geometry, &[LEFT, RIGHT], CROP_SETTLE_MS - 1),
            Some(Way::Window { .. })
        ));
        assert_eq!(
            selector.way(geometry, &[LEFT, RIGHT], CROP_SETTLE_MS),
            Some(Way::Crop {
                monitor: LEFT,
                rect: Rect::new(100, 200, 1380, 920),
            })
        );
    }

    #[test]
    fn the_crop_follows_a_move_to_another_monitor_in_its_coordinates() {
        let mut selector = WaySelector::default();
        let geometry = window(Rect::new(100, 100, 900, 700));
        selector.way(geometry, &[LEFT, RIGHT], 0);
        selector.way(geometry, &[LEFT, RIGHT], CROP_SETTLE_MS);
        let moved = window(Rect::new(2660, 100, 3460, 700));
        assert_eq!(
            selector.way(moved, &[LEFT, RIGHT], CROP_SETTLE_MS + 16),
            Some(Way::Crop {
                monitor: RIGHT,
                rect: Rect::new(100, 100, 900, 700),
            })
        );
    }

    #[test]
    fn a_covered_window_leaves_the_crop_at_once_and_comes_back_only_after_settling() {
        let mut selector = WaySelector::default();
        let clear = window(Rect::new(100, 100, 900, 700));
        selector.way(clear, &[LEFT], 0);
        assert!(matches!(
            selector.way(clear, &[LEFT], CROP_SETTLE_MS),
            Some(Way::Crop { .. })
        ));
        let covered = WindowGeometry {
            covered: true,
            ..clear
        };
        assert_eq!(
            selector.way(covered, &[LEFT], CROP_SETTLE_MS + 16),
            Some(Way::Window {
                rect: Rect::new(8, 31, 808, 631),
            })
        );
        let back = CROP_SETTLE_MS + 32;
        assert!(matches!(
            selector.way(clear, &[LEFT], back),
            Some(Way::Window { .. })
        ));
        assert!(matches!(
            selector.way(clear, &[LEFT], back + CROP_SETTLE_MS),
            Some(Way::Crop { .. })
        ));
    }

    #[test]
    fn a_window_across_two_monitors_or_off_screen_or_on_a_rotated_one_is_window_captured() {
        let rotated = Monitor {
            rotated: true,
            ..LEFT
        };
        for (client, monitors) in [
            (Rect::new(2000, 100, 3000, 700), vec![LEFT, RIGHT]),
            (Rect::new(-3000, 100, -1720, 820), vec![LEFT, RIGHT]),
            (Rect::new(100, 100, 900, 700), vec![rotated]),
        ] {
            let mut selector = WaySelector::default();
            for now in [0, CROP_SETTLE_MS, 10 * CROP_SETTLE_MS] {
                assert!(
                    matches!(
                        selector.way(window(client), &monitors, now),
                        Some(Way::Window { .. })
                    ),
                    "{client:?}"
                );
            }
        }
    }

    #[test]
    fn a_minimized_window_keeps_the_last_picture_and_settles_again_after() {
        let mut selector = WaySelector::default();
        let clear = window(Rect::new(100, 100, 900, 700));
        selector.way(clear, &[LEFT], 0);
        selector.way(clear, &[LEFT], CROP_SETTLE_MS);
        let minimized = WindowGeometry {
            minimized: true,
            ..clear
        };
        assert_eq!(selector.way(minimized, &[LEFT], 1_000), None);
        assert!(matches!(
            selector.way(clear, &[LEFT], 1_016),
            Some(Way::Window { .. })
        ));
    }

    #[test]
    fn the_window_crop_is_the_client_area_inside_the_frame_with_even_sides() {
        let mut selector = WaySelector::default();
        let geometry = WindowGeometry {
            client: Rect::new(10, 40, 811, 641),
            frame: Rect::new(2, 9, 819, 649),
            minimized: false,
            covered: true,
        };
        assert_eq!(
            selector.way(geometry, &[LEFT], 0),
            Some(Way::Window {
                rect: Rect::new(8, 31, 808, 631),
            })
        );
    }

    #[test]
    fn rectangles_overlap_contain_and_clamp() {
        let a = Rect::new(0, 0, 10, 10);
        assert!(a.overlaps(Rect::new(9, 9, 20, 20)));
        assert!(!a.overlaps(Rect::new(10, 0, 20, 10)));
        assert!(a.contains(Rect::new(0, 0, 10, 10)));
        assert!(!a.contains(Rect::new(-1, 0, 10, 10)));
        assert_eq!(Rect::new(-5, 3, 15, 8).clamped(a), Rect::new(0, 3, 10, 8));
        assert_eq!(even(Rect::new(1, 1, 8, 6)), Rect::new(1, 1, 7, 5));
    }
}
