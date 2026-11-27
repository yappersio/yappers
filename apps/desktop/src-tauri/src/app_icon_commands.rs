//! The app icon follows the active look (lane app-icon, owner 2026-11-19).
//! One PNG per look is built from that look's brand mark and colour tokens by
//! `scripts/generate-app-icons.mjs`. Desktop replaces the icon on every window
//! and, on macOS, the dock icon; Android enables the look's activity alias and
//! iOS sets the matching alternate icon. `None` is the default look, whose
//! bytes are the approved shipped icon.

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

#[cfg(not(any(target_os = "android", target_os = "ios")))]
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
