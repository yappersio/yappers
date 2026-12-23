//! The app icon follows the active look (lane app-icon, decision 2026-11-19).
//! One PNG per look is built from that look's brand mark and colour tokens by
//! `scripts/generate-app-icons.mjs`. Desktop replaces the icon on every window
//! and, on macOS, the dock icon; Android enables the look's activity alias and
//! iOS sets the matching alternate icon. `None` is the default look, whose
//! bytes are the approved shipped icon.
//!
//! On Windows the switch uses the look's multi-size `.ico` instead of the
//! 512 px PNG (icon polish, 2026-12-04): Tauri's `set_icon` hands Windows one
//! bitmap for the small (title bar) icon only, and a 512 px bird shrunk to
//! 16 px became a white blob. Here the title bar, Alt+Tab and taskbar get the
//! hinted frame drawn for their own size, and the tray follows the look too.

use tauri::AppHandle;

use crate::command_error::CommandError;

/// The look whose icon is the shipped default.
const DEFAULT_LOOK: &str = "sky-light";

/// The runtime PNG of each look, embedded so a switch never reads the disk.
const LOOK_PNGS: &[(&str, &[u8])] = &[
    (
        "sky-light",
        include_bytes!("../icons/looks/sky-light/icon.png"),
    ),
    (
        "sky-dark",
        include_bytes!("../icons/looks/sky-dark/icon.png"),
    ),
    (
        "night-dark",
        include_bytes!("../icons/looks/night-dark/icon.png"),
    ),
    (
        "lens-light",
        include_bytes!("../icons/looks/lens-light/icon.png"),
    ),
    (
        "lens-dark",
        include_bytes!("../icons/looks/lens-dark/icon.png"),
    ),
    (
        "horizon-dark",
        include_bytes!("../icons/looks/horizon-dark/icon.png"),
    ),
    (
        "pixel-light",
        include_bytes!("../icons/looks/pixel-light/icon.png"),
    ),
    (
        "pixel-dark",
        include_bytes!("../icons/looks/pixel-dark/icon.png"),
    ),
    (
        "relay-dark",
        include_bytes!("../icons/looks/relay-dark/icon.png"),
    ),
    (
        "terminal-dark",
        include_bytes!("../icons/looks/terminal-dark/icon.png"),
    ),
];

/// The multi-size Windows icon of each look; its frames up to 40 px are drawn
/// for their size by `scripts/generate-app-icons.mjs`.
#[cfg(windows)]
const LOOK_ICOS: &[(&str, &[u8])] = &[
    (
        "sky-light",
        include_bytes!("../icons/looks/sky-light/icon.ico"),
    ),
    (
        "sky-dark",
        include_bytes!("../icons/looks/sky-dark/icon.ico"),
    ),
    (
        "night-dark",
        include_bytes!("../icons/looks/night-dark/icon.ico"),
    ),
    (
        "lens-light",
        include_bytes!("../icons/looks/lens-light/icon.ico"),
    ),
    (
        "lens-dark",
        include_bytes!("../icons/looks/lens-dark/icon.ico"),
    ),
    (
        "horizon-dark",
        include_bytes!("../icons/looks/horizon-dark/icon.ico"),
    ),
    (
        "pixel-light",
        include_bytes!("../icons/looks/pixel-light/icon.ico"),
    ),
    (
        "pixel-dark",
        include_bytes!("../icons/looks/pixel-dark/icon.ico"),
    ),
    (
        "relay-dark",
        include_bytes!("../icons/looks/relay-dark/icon.ico"),
    ),
    (
        "terminal-dark",
        include_bytes!("../icons/looks/terminal-dark/icon.ico"),
    ),
];

/// The icon of `look`; `None` restores the default look's icon.
fn look_png(look: Option<&str>) -> Result<(&'static str, &'static [u8]), CommandError> {
    let look = look.unwrap_or(DEFAULT_LOOK);
    LOOK_PNGS
        .iter()
        .find(|(id, _)| *id == look)
        .map(|(id, png)| (*id, *png))
        .ok_or_else(|| CommandError::from_code("invalid_app_icon_look"))
}

/// Applies the icon of `look` to the running app; `None` restores the default.
/// No restart: desktop windows and the macOS dock change in place, Android
/// switches its launcher alias, iOS sets its alternate icon.
#[tauri::command]
pub fn set_app_icon(app: AppHandle, look: Option<String>) -> Result<(), CommandError> {
    let (_, png) = look_png(look.as_deref())?;
    apply(&app, look.as_deref(), png).map_err(|error| {
        let label = look.as_deref().unwrap_or(DEFAULT_LOOK);
        tracing::warn!(%error, look = label, "the app icon could not be changed");
        CommandError::from_code("app_icon_unavailable")
    })
}

#[cfg(not(any(target_os = "android", target_os = "ios", windows)))]
fn apply<R: tauri::Runtime>(
    app: &AppHandle<R>,
    _look: Option<&str>,
    png: &[u8],
) -> Result<(), String> {
    use tauri::Manager;
    use tauri::image::Image;

    let image = Image::from_bytes(png).map_err(|error| error.to_string())?;
    for window in app.webview_windows().values() {
        // A window that is closing has no icon to set; the others still get it.
        if let Err(error) = window.set_icon(image.clone()) {
            tracing::warn!(%error, label = window.label(), "a window kept its previous icon");
        }
    }
    #[cfg(target_os = "macos")]
    {
        let png = png.to_vec();
        app.run_on_main_thread(move || set_dock_icon(&png))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
fn apply<R: tauri::Runtime>(
    app: &AppHandle<R>,
    look: Option<&str>,
    _png: &[u8],
) -> Result<(), String> {
    use tauri::Manager;
    use tauri::image::Image;

    let look = look.unwrap_or(DEFAULT_LOOK);
    let ico = LOOK_ICOS
        .iter()
        .find(|(id, _)| *id == look)
        .map(|(_, ico)| *ico)
        .ok_or_else(|| format!("no Windows icon for {look}"))?;
    let mut changed = 0;
    let mut tray_small = None;
    for window in app.webview_windows().values() {
        // Each window's own monitor DPI: the small and big sizes differ per monitor.
        let dpi = window
            .scale_factor()
            .ok()
            .map(|scale| (scale * f64::from(windows_icon::BASE_DPI)).round() as u32);
        let small = windows_icon::system_size(true, dpi);
        let big = windows_icon::system_size(false, dpi);
        tray_small.get_or_insert(small);
        let hwnd = match window.hwnd() {
            Ok(hwnd) => hwnd.0 as isize,
            Err(error) => {
                tracing::warn!(%error, label = window.label(), "a window kept its previous icon");
                continue;
            }
        };
        match windows_icon::set(hwnd, ico, small, big) {
            Ok(()) => changed += 1,
            Err(error) => {
                tracing::warn!(%error, label = window.label(), "a window kept its previous icon")
            }
        }
    }
    windows_icon::release_previous(2 * changed);
    if let Some(tray) = app.tray_by_id(crate::window_lifecycle::TRAY_ID) {
        let small = tray_small.unwrap_or_else(|| windows_icon::system_size(true, None));
        let frame = ico_frame(ico, small).ok_or("the icon has no frames")?;
        let image = Image::from_bytes(frame).map_err(|error| error.to_string())?;
        tray.set_icon(Some(image))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The PNG frame of a PNG-framed `.ico` drawn for `size` px: the smallest
/// frame at least that big, or the biggest one when every frame is smaller.
#[cfg_attr(not(windows), allow(dead_code))]
fn ico_frame(ico: &[u8], size: u32) -> Option<&[u8]> {
    let count = usize::from(u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?));
    let mut best: Option<(u32, &[u8])> = None;
    for index in 0..count {
        let entry = ico.get(6 + index * 16..6 + (index + 1) * 16)?;
        let side = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let length = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let frame = ico.get(offset..offset.checked_add(length)?)?;
        let better = match best {
            None => true,
            Some((current, _)) if current < size => side > current,
            Some((current, _)) => side >= size && side < current,
        };
        if better {
            best = Some((side, frame));
        }
    }
    best.map(|(_, frame)| frame)
}

/// The Win32 side of the Windows switch: one HICON per icon slot, each made
/// from the frame drawn for the size Windows shows that slot at.
#[cfg(windows)]
mod windows_icon {
    use std::sync::Mutex;

    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL,
        LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
    };

    /// The DPI at which one device pixel is one logical pixel (100% scaling).
    pub(super) const BASE_DPI: u32 = 96;

    /// `CreateIconFromResourceEx`'s `dwVer` for an icon resource: the version Windows documents
    /// as 0x00030000.
    const ICON_RESOURCE_VERSION: u32 = 0x0003_0000;

    /// The icons the windows show now, as raw handles; the previous set is
    /// destroyed once every window has the new one.
    static CURRENT: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    /// The pixel size of the small (title bar, tray) or big (taskbar, Alt+Tab) icon, at the
    /// window's monitor DPI when it is known (per-monitor DPI), else the system's.
    pub(super) fn system_size(small: bool, dpi: Option<u32>) -> u32 {
        let metric = if small { SM_CXSMICON } else { SM_CXICON };
        let size = match dpi.filter(|dpi| *dpi > 0) {
            Some(dpi) => unsafe { GetSystemMetricsForDpi(metric, dpi) },
            None => unsafe { GetSystemMetrics(metric) },
        };
        u32::try_from(size)
            .ok()
            .filter(|size| *size > 0)
            .unwrap_or(if small { 16 } else { 32 })
    }

    fn icon(ico: &[u8], size: u32) -> Result<HICON, String> {
        let frame = super::ico_frame(ico, size).ok_or("the icon has no frames")?;
        let side = i32::try_from(size).map_err(|error| error.to_string())?;
        // A PNG frame is a valid icon resource on Vista and later.
        unsafe {
            CreateIconFromResourceEx(
                frame,
                true,
                ICON_RESOURCE_VERSION,
                side,
                side,
                LR_DEFAULTCOLOR,
            )
        }
        .map_err(|error| error.to_string())
    }

    pub(super) fn set(hwnd: isize, ico: &[u8], small: u32, big: u32) -> Result<(), String> {
        let small = icon(ico, small)?;
        let big = match icon(ico, big) {
            Ok(big) => big,
            Err(error) => {
                let _ = unsafe { DestroyIcon(small) };
                return Err(error);
            }
        };
        let hwnd = HWND(hwnd as _);
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small.0 as isize)),
            );
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big.0 as isize)),
            );
        }
        let mut current = CURRENT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        current.extend([small.0 as isize, big.0 as isize]);
        Ok(())
    }

    /// Destroys the icons of an earlier switch, once no window shows them.
    pub(super) fn release_previous(keep: usize) {
        let mut current = CURRENT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let stale = current.len().saturating_sub(keep);
        for handle in current.drain(..stale) {
            let _ = unsafe { DestroyIcon(HICON(handle as _)) };
        }
    }
}

/// The macOS dock icon, on the main thread: `NSApplication`'s app icon API
/// takes an `NSImage` and replaces the bundle icon without a restart.
#[cfg(target_os = "macos")]
fn set_dock_icon(png: &[u8]) {
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, msg_send};
    use objc2_foundation::NSData;

    let Some(application_class) = AnyClass::get(c"NSApplication") else {
        return;
    };
    let Some(image_class) = AnyClass::get(c"NSImage") else {
        return;
    };
    let data = NSData::with_bytes(png);
    let Some(image) = NonNull::<AnyObject>::new(unsafe {
        let allocated: *mut AnyObject = msg_send![image_class, alloc];
        msg_send![allocated, initWithData: &*data]
    }) else {
        return;
    };
    // The dock keeps its own reference; ours ends with this switch.
    let Some(image) = (unsafe { Retained::from_raw(image.as_ptr()) }) else {
        return;
    };
    let application: *mut AnyObject = unsafe { msg_send![application_class, sharedApplication] };
    let _marker = MainThreadMarker::new();
    let _: () = unsafe { msg_send![application, setApplicationIconImage: &*image] };
}

#[cfg(target_os = "android")]
fn apply<R: tauri::Runtime>(
    _app: &AppHandle<R>,
    look: Option<&str>,
    _png: &[u8],
) -> Result<(), String> {
    crate::android_app_icon::set(look)
}

#[cfg(target_os = "ios")]
fn apply<R: tauri::Runtime>(
    app: &AppHandle<R>,
    look: Option<&str>,
    _png: &[u8],
) -> Result<(), String> {
    let alternate = match look {
        // The primary AppIcon is the default look, and null restores it.
        None | Some(DEFAULT_LOOK) => None,
        Some("sky-dark") => Some("AppIconSkyDark"),
        Some("night-dark") => Some("AppIconNightDark"),
        Some("lens-light") => Some("AppIconLensLight"),
        Some("lens-dark") => Some("AppIconLensDark"),
        Some("horizon-dark") => Some("AppIconHorizonDark"),
        Some("pixel-light") => Some("AppIconPixelLight"),
        Some("pixel-dark") => Some("AppIconPixelDark"),
        Some("relay-dark") => Some("AppIconRelayDark"),
        Some("terminal-dark") => Some("AppIconTerminalDark"),
        Some(other) => return Err(format!("no iOS icon for {other}")),
    };
    let alternate = alternate.map(str::to_owned);
    app.run_on_main_thread(move || set_alternate_icon(alternate.as_deref()))
        .map_err(|error| error.to_string())
}

/// `UIApplication.setAlternateIconName:` on the main thread; the system shows
/// its own "You have changed the icon" notice, which is expected.
#[cfg(target_os = "ios")]
fn set_alternate_icon(name: Option<&str>) {
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, msg_send};
    use objc2_foundation::NSString;

    let Some(application_class) = AnyClass::get(c"UIApplication") else {
        return;
    };
    let application: *mut AnyObject = unsafe { msg_send![application_class, sharedApplication] };
    let _marker = MainThreadMarker::new();
    let handler: *const std::ffi::c_void = std::ptr::null();
    match name {
        Some(name) => {
            let name = NSString::from_str(name);
            let _: () = unsafe {
                msg_send![application, setAlternateIconName: &*name, completionHandler: handler]
            };
        }
        None => {
            let no_name: *const NSString = std::ptr::null();
            let _: () = unsafe {
                msg_send![application, setAlternateIconName: no_name, completionHandler: handler]
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Every look id, in picker order; the same list the frontend's `LOOK_IDS` has.
    const LOOK_IDS: &[&str] = &[
        "sky-light",
        "sky-dark",
        "night-dark",
        "lens-light",
        "lens-dark",
        "horizon-dark",
        "pixel-light",
        "pixel-dark",
        "relay-dark",
        "terminal-dark",
    ];

    #[test]
    fn every_look_has_exactly_one_runtime_icon() {
        let ids: BTreeSet<_> = LOOK_PNGS.iter().map(|(look, _)| *look).collect();
        assert_eq!(ids.len(), LOOK_PNGS.len(), "a look repeats");
        assert_eq!(ids, LOOK_IDS.iter().copied().collect::<BTreeSet<_>>());
        for (look, png) in LOOK_PNGS {
            assert!(
                png.starts_with(&[0x89, b'P', b'N', b'G']),
                "{look} is not a PNG"
            );
            assert!(
                png.len() > 1_000,
                "{look} is too small to be the runtime icon"
            );
        }
    }

    /// A PNG-framed .ico with one entry per size, each frame its size as one byte.
    fn fake_ico(sizes: &[u32]) -> Vec<u8> {
        let mut ico = vec![0, 0, 1, 0];
        ico.extend(u16::try_from(sizes.len()).expect("count").to_le_bytes());
        let mut offset = 6 + sizes.len() * 16;
        for size in sizes {
            let side = if *size == 256 {
                0
            } else {
                u8::try_from(*size).expect("side")
            };
            ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
            ico.extend(1u32.to_le_bytes());
            ico.extend(u32::try_from(offset).expect("offset").to_le_bytes());
            offset += 1;
        }
        ico.extend(sizes.iter().map(|size| (*size % 256) as u8));
        ico
    }

    #[test]
    fn the_frame_for_a_size_is_the_smallest_that_is_big_enough() {
        let ico = fake_ico(&[32, 16, 20, 24, 40, 48, 64, 256]);
        assert_eq!(ico_frame(&ico, 16), Some(&[16u8][..]));
        assert_eq!(ico_frame(&ico, 20), Some(&[20u8][..]));
        assert_eq!(ico_frame(&ico, 30), Some(&[32u8][..]));
        assert_eq!(ico_frame(&ico, 32), Some(&[32u8][..]));
        assert_eq!(ico_frame(&ico, 96), Some(&[0u8][..]));
        assert_eq!(ico_frame(&ico, 512), Some(&[0u8][..]));
        assert_eq!(ico_frame(&fake_ico(&[]), 16), None);
        assert_eq!(ico_frame(&ico[..20], 16), None);
    }

    #[test]
    fn every_shipped_ico_has_a_drawn_frame_for_each_small_size() {
        for look in LOOK_IDS {
            let ico = std::fs::read(format!(
                "{}/icons/looks/{look}/icon.ico",
                env!("CARGO_MANIFEST_DIR")
            ))
            .expect("look icon");
            for size in [16, 20, 24, 32, 40, 48, 256] {
                let frame = ico_frame(&ico, size).expect("frame");
                assert!(
                    frame.starts_with(&[0x89, b'P', b'N', b'G']),
                    "{look} {size}"
                );
                let width = u32::from_be_bytes(frame[16..20].try_into().expect("width"));
                assert_eq!(width, size, "{look} has no {size} px frame");
            }
        }
    }

    #[test]
    fn no_look_restores_the_default_icon() {
        assert_eq!(look_png(None).expect("default").0, DEFAULT_LOOK);
        assert_eq!(
            look_png(Some(DEFAULT_LOOK)).expect("default").0,
            DEFAULT_LOOK
        );
        assert!(look_png(Some("no-such-look")).is_err());
    }
}
