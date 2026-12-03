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
//! capture. A switch from the crop to a window capture that has no picture
//! yet keeps showing the crop's last picture until it has ([`holds_crop`]). A window that gets covered leaves the crop at once, so another
//! app's window is never shared; it comes back to the crop only after
//! [`CROP_SETTLE_MS`] of being clear, so a passing tooltip or toast does not
//! flip the capture back and forth. A crop that could not run (the monitor
//! cannot be duplicated) is not tried again for [`CROP_RETRY_MS`].

/// How long the window must stay clear before the crop is used again.
pub(crate) const CROP_SETTLE_MS: u64 = 500;
/// How long a crop that could not run is not tried again.
pub(crate) const CROP_RETRY_MS: u64 = 8_000;

/// How an output is turned against its native orientation (DXGI's
/// `DXGI_MODE_ROTATION`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    /// DXGI's value: 2 is 90 degrees, 3 is 180, 4 is 270; anything else none.
    pub(crate) const fn of_dxgi(value: i32) -> Self {
        match value {
            2 => Self::Quarter,
            3 => Self::Half,
            4 => Self::ThreeQuarters,
            _ => Self::None,
        }
    }

    /// Whether the picture's sides swap when it is turned upright.
    pub(crate) const fn swaps_sides(self) -> bool {
        matches!(self, Self::Quarter | Self::ThreeQuarters)
    }
}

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
    /// A rotated monitor's duplicated image is not upright: a whole-screen
    /// share turns it, a window is not cropped from it.
    pub(crate) rotation: Rotation,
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
    /// The first window found lying over the client area, by its handle.
    pub(crate) coverer: Option<isize>,
}

impl WindowGeometry {
    /// Whether another window lies over the client area.
    pub(crate) const fn covered(&self) -> bool {
        self.coverer.is_some()
    }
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

/// What the cover test reads of one window above the shared one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Above {
    /// Visible, not minimized and not cloaked.
    pub(crate) shown: bool,
    /// Its display affinity keeps it out of every capture
    /// (`WDA_EXCLUDEFROMCAPTURE`): Desktop Duplication shows what lies under
    /// it, so the crop cannot share it.
    pub(crate) excluded_from_capture: bool,
    /// A layered window whose constant alpha is 0: nothing of it is drawn.
    pub(crate) fully_transparent: bool,
    /// A click-through window of the shared window's own process (its own
    /// overlay).
    pub(crate) own_click_through: bool,
    /// Owned by the shared window (its own popup or tooltip).
    pub(crate) owned: bool,
    /// DWM's visible frame, in desktop coordinates.
    pub(crate) frame: Option<Rect>,
}

/// Whether `above` covers `client`: any window that can show in the
/// duplicated image over the client area does (privacy first), whoever
/// shows it; one that cannot appear there -- excluded from capture, fully
/// transparent, or without area -- does not.
pub(crate) fn covers(above: Above, client: Rect) -> bool {
    above.shown
        && !above.excluded_from_capture
        && !above.fully_transparent
        && !above.own_click_through
        && !above.owned
        && above
            .frame
            .is_some_and(|frame| !frame.is_empty() && frame.overlaps(client))
}

/// The monitor that holds all of `client`, where it can be cropped from.
pub(crate) fn crop_monitor(client: Rect, monitors: &[Monitor]) -> Option<Monitor> {
    monitors
        .iter()
        .copied()
        .find(|monitor| monitor.rotation == Rotation::None && monitor.desktop.contains(client))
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

/// Whether a step that wants the window's own capture keeps showing the
/// crop's last picture instead: the way before was the crop and has a
/// picture, and the window's capture has none yet (it just started). No step
/// is ever without a picture on a switch, and nothing new is taken from the
/// crop while it is held.
pub(crate) fn holds_crop(
    before: Option<Way>,
    window_has_picture: bool,
    crop_has_picture: bool,
) -> bool {
    matches!(before, Some(Way::Crop { .. })) && !window_has_picture && crop_has_picture
}

/// Chooses the way of each frame (see the module doc).
#[derive(Debug, Default)]
pub(crate) struct WaySelector {
    /// Since when the crop has been possible without a break, in ms.
    clear_since: Option<u64>,
    cropping: bool,
    /// Until when, in ms, the crop is not tried after it could not run.
    retry_at: Option<u64>,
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
        let may_crop = !geometry.covered() && self.retry_at.is_none_or(|at| now_ms >= at);
        let monitor = may_crop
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

    /// The crop could not run at `now_ms`: the window's own capture until
    /// [`CROP_RETRY_MS`] passed, then the crop settles again.
    pub(crate) fn crop_failed(&mut self, now_ms: u64) {
        self.cropping = false;
        self.clear_since = None;
        self.retry_at = Some(now_ms + CROP_RETRY_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Monitor = Monitor {
        output: 0,
        adapter: 0,
        desktop: Rect::new(0, 0, 2560, 1440),
        rotation: Rotation::None,
    };
    const RIGHT: Monitor = Monitor {
        output: 1,
        adapter: 0,
        desktop: Rect::new(2560, 0, 4480, 1080),
        rotation: Rotation::None,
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
            coverer: None,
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
            coverer: Some(1),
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
            rotation: Rotation::Quarter,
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
            coverer: Some(1),
        };
        assert_eq!(
            selector.way(geometry, &[LEFT], 0),
            Some(Way::Window {
                rect: Rect::new(8, 31, 808, 631),
            })
        );
    }

    #[test]
    fn a_crop_that_could_not_run_is_not_tried_again_until_the_retry_passed() {
        let mut selector = WaySelector::default();
        let clear = window(Rect::new(100, 100, 900, 700));
        selector.way(clear, &[LEFT], 0);
        assert!(matches!(
            selector.way(clear, &[LEFT], CROP_SETTLE_MS),
            Some(Way::Crop { .. })
        ));
        let failed_at = CROP_SETTLE_MS + 16;
        selector.crop_failed(failed_at);
        for now in [
            failed_at,
            failed_at + CROP_SETTLE_MS * 2,
            failed_at + CROP_RETRY_MS - 1,
        ] {
            assert!(
                matches!(selector.way(clear, &[LEFT], now), Some(Way::Window { .. })),
                "{now}"
            );
        }
        // After the retry it settles again before cropping.
        let retry = failed_at + CROP_RETRY_MS;
        assert!(matches!(
            selector.way(clear, &[LEFT], retry),
            Some(Way::Window { .. })
        ));
        assert!(matches!(
            selector.way(clear, &[LEFT], retry + CROP_SETTLE_MS),
            Some(Way::Crop { .. })
        ));
    }

    #[test]
    fn only_a_window_that_can_show_over_the_client_area_covers_it() {
        let client = Rect::new(100, 100, 900, 700);
        let over = Above {
            shown: true,
            frame: Some(Rect::new(0, 0, 400, 400)),
            ..Above::default()
        };
        // Another app's window, click-through or not, covers: it is drawn.
        assert!(covers(over, client));
        for clear in [
            Above {
                shown: false,
                ..over
            },
            Above {
                excluded_from_capture: true,
                ..over
            },
            Above {
                fully_transparent: true,
                ..over
            },
            Above {
                own_click_through: true,
                ..over
            },
            Above {
                owned: true,
                ..over
            },
            Above {
                frame: None,
                ..over
            },
            // A zero-area strip, and one beside the client area.
            Above {
                frame: Some(Rect::new(100, 100, 900, 100)),
                ..over
            },
            Above {
                frame: Some(Rect::new(900, 100, 1000, 700)),
                ..over
            },
        ] {
            assert!(!covers(clear, client), "{clear:?}");
        }
        // A two-pixel strip over the edge (an auto-hide taskbar) is drawn: it covers.
        assert!(covers(
            Above {
                frame: Some(Rect::new(0, 698, 2560, 700)),
                ..over
            },
            client
        ));
    }

    #[test]
    fn a_switch_to_the_window_holds_the_crop_until_the_window_has_a_picture() {
        let crop = Some(Way::Crop {
            monitor: LEFT,
            rect: Rect::new(0, 0, 10, 10),
        });
        let window = Some(Way::Window {
            rect: Rect::new(0, 0, 10, 10),
        });
        assert!(holds_crop(crop, false, true));
        // The window's first picture ends the hold.
        assert!(!holds_crop(crop, true, true));
        // Nothing to hold: no crop picture, or the way was not the crop.
        assert!(!holds_crop(crop, false, false));
        assert!(!holds_crop(window, false, true));
        assert!(!holds_crop(None, false, true));
    }

    #[test]
    fn rotations_read_dxgi_and_tell_when_the_sides_swap() {
        assert_eq!(Rotation::of_dxgi(1), Rotation::None);
        assert_eq!(Rotation::of_dxgi(0), Rotation::None);
        assert!(Rotation::of_dxgi(2).swaps_sides());
        assert!(!Rotation::of_dxgi(3).swaps_sides());
        assert!(Rotation::of_dxgi(4).swaps_sides());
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
