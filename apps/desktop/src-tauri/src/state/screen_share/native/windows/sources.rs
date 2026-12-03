//! What the native share picker lists on Windows, and what the capture
//! measures of a shared window each frame.
//!
//! - **Monitors:** every output attached to the desktop, on every adapter.
//! - **Windows:** the windows Alt+Tab would show -- visible, not cloaked, no
//!   tool window, unowned or an app window, with a title, of another
//!   process than this app's.
//! - **Thumbnails:** a small PNG of each, from `PrintWindow` (with the full
//!   content flag, which draws DirectX windows too) or from the screen;
//!   the platform keeps them for a few seconds, so the open picker's
//!   refreshes stay cheap.
//! - **Covered:** a window counts as covered when a window above it in the
//!   z-order that can show in the duplicated image overlaps its client area
//!   (`select::covers`): visible and uncloaked, not one it owns, not kept
//!   out of capture by its display affinity, not a fully transparent layered
//!   window, and with an area. A click-through window counts too when
//!   another process shows it (an overlay would otherwise be shared through
//!   the crop); only the shared app's own click-through windows do not.
//! - **Hung windows** get no thumbnail: `PrintWindow` would wait on them.
//! - **Identity:** a listed window is kept with its process and class, so a
//!   handle Windows gave to another window since is not shared.

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleDC,
                CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, HBITMAP,
                HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
            },
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetClientRect,
            GetLayeredWindowAttributes, GetWindow, GetWindowDisplayAffinity, GetWindowLongPtrW,
            GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow,
            IsIconic, IsWindow, IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
            WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        },
    },
    core::BOOL,
};

use super::select::{Above, Monitor, Rect, Rotation, WindowGeometry, covers};

/// `PW_RENDERFULLCONTENT`: draws windows whose content DWM composes too.
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// The longest side of a thumbnail, in pixels.
pub(crate) const THUMBNAIL_SIDE: i32 = 240;
/// How far up the z-order the cover check looks.
const MAX_WINDOWS_ABOVE: usize = 2_048;

/// A monitor of the desktop, as the picker lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MonitorSource {
    pub(crate) monitor: Monitor,
    /// Its place among all monitors, from 1, for "Screen 1".
    pub(crate) number: u32,
}

/// A window, as the picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowSource {
    pub(crate) window: isize,
    pub(crate) title: String,
    pub(crate) client: Rect,
    pub(crate) minimized: bool,
}

/// Every monitor attached to the desktop, on every adapter.
pub(crate) fn monitors() -> Vec<MonitorSource> {
    let mut found = Vec::new();
    // SAFETY: DXGI enumeration with values this function owns.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return found;
    };
    for adapter in 0.. {
        // SAFETY: as above.
        let Ok(dxgi_adapter) = (unsafe { factory.EnumAdapters1(adapter) }) else {
            break;
        };
        for output in 0.. {
            // SAFETY: as above.
            let Ok(dxgi_output) = (unsafe { dxgi_adapter.EnumOutputs(output) }) else {
                break;
            };
            // SAFETY: as above.
            let Ok(desc) = (unsafe { dxgi_output.GetDesc() }) else {
                continue;
            };
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let rect = desc.DesktopCoordinates;
            found.push(MonitorSource {
                monitor: Monitor {
                    output,
                    adapter,
                    desktop: Rect::new(rect.left, rect.top, rect.right, rect.bottom),
                    rotation: Rotation::of_dxgi(desc.Rotation.0),
                },
                number: 0,
            });
        }
    }
    // The primary monitor (at the desktop's origin) first, then left to right.
    found.sort_by_key(|each| {
        let desktop = each.monitor.desktop;
        (
            !(desktop.left == 0 && desktop.top == 0),
            desktop.left,
            desktop.top,
        )
    });
    for (index, each) in found.iter_mut().enumerate() {
        each.number = u32::try_from(index + 1).unwrap_or(u32::MAX);
    }
    found
}

fn ex_style(window: HWND) -> u32 {
    // SAFETY: reads a style of a window handle; a gone window reads 0.
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
    // The extended style is a 32-bit value.
    style as u32
}

fn cloaked(window: HWND) -> bool {
    let mut value = 0_u32;
    // SAFETY: a u32 out-value of the attribute's size.
    let read = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut value).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    read.is_ok() && value != 0
}

fn title(window: HWND) -> String {
    // SAFETY: reads a window's title into a buffer of the reported length.
    unsafe {
        let length = GetWindowTextLengthW(window);
        if length <= 0 {
            return String::new();
        }
        let mut buffer = vec![0_u16; length as usize + 1];
        let copied = GetWindowTextW(window, &mut buffer);
        String::from_utf16_lossy(&buffer[..copied.max(0) as usize])
    }
}

/// The window's client area in desktop coordinates.
fn client_rect(window: HWND) -> Option<Rect> {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: out-values of a window handle.
    unsafe {
        GetClientRect(window, &mut client).ok()?;
        ClientToScreen(window, &mut origin)
            .as_bool()
            .then_some(())?;
    }
    Some(Rect::new(
        origin.x,
        origin.y,
        origin.x + client.right,
        origin.y + client.bottom,
    ))
}

/// DWM's visible frame of the window, in desktop coordinates.
fn frame_rect(window: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: a RECT out-value of the attribute's size.
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    Some(Rect::new(rect.left, rect.top, rect.right, rect.bottom))
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: an out-value of a window handle.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Whether the window belongs in the picker (see the module doc).
fn listable(window: HWND, own_process: u32) -> bool {
    // SAFETY: reads states of a window handle.
    if !unsafe { IsWindowVisible(window) }.as_bool() || cloaked(window) {
        return false;
    }
    let style = ex_style(window);
    if style & WS_EX_TOOLWINDOW.0 != 0 {
        return false;
    }
    // SAFETY: as above.
    let owned = unsafe { GetWindow(window, GW_OWNER) }.is_ok_and(|owner| !owner.is_invalid());
    if owned && style & WS_EX_APPWINDOW.0 == 0 {
        return false;
    }
    process_of(window) != own_process && !title(window).trim().is_empty()
}

/// The windows the picker lists, front to back.
pub(crate) fn windows() -> Vec<WindowSource> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector `windows` passed, alive for the call.
        let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
        list.push(window);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into the vector behind the pointer.
    let _ = unsafe { EnumWindows(Some(each), LPARAM((&raw mut all) as isize)) };
    let own = std::process::id();
    all.into_iter()
        .filter(|window| listable(*window, own))
        .filter_map(|window| {
            Some(WindowSource {
                window: window.0 as isize,
                title: title(window),
                client: client_rect(window)?,
                // SAFETY: reads a state of a window handle.
                minimized: unsafe { IsIconic(window) }.as_bool(),
            })
        })
        .collect()
}

/// Who a window is: its process and its class. A handle reused for another
/// window has another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowIdentity {
    process: u32,
    class: String,
}

/// `window`'s identity now; `None` once it is gone.
pub(crate) fn identity(window: isize) -> Option<WindowIdentity> {
    let window = HWND(window as *mut c_void);
    // SAFETY: reads states of a window handle into a local buffer.
    unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return None;
        }
        let mut class = [0_u16; 256];
        let length = GetClassNameW(window, &mut class);
        Some(WindowIdentity {
            process: process_of(window),
            class: String::from_utf16_lossy(&class[..length.max(0) as usize]),
        })
    }
}

/// What a log says of a window: its class and its program's file name
/// (`Discord.exe`), never its title. Empty where Windows does not say.
pub(crate) fn describe(window: isize) -> (String, String) {
    let window = HWND(window as *mut c_void);
    let mut class = [0_u16; 256];
    // SAFETY: reads a window's class into a local buffer.
    let length = unsafe { GetClassNameW(window, &mut class) };
    let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
    let program = program_name(process_of(window)).unwrap_or_default();
    (class, program)
}

/// The file name of `process`'s program.
fn program_name(process: u32) -> Option<String> {
    // SAFETY: a limited query handle, closed before returning; the path is
    // read into a local buffer of the length passed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let mut path = [0_u16; 1_024];
        let mut length = path.len() as u32;
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        read.ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_owned)
    }
}

/// Whether the handle still names a window the picker would list.
pub(crate) fn still_listable(window: isize) -> bool {
    let window = HWND(window as *mut c_void);
    // SAFETY: reads a state of a window handle.
    unsafe { IsWindow(Some(window)) }.as_bool() && listable(window, std::process::id())
}

/// Whether `owner` owns `window`, directly or further up.
fn owned_by(window: HWND, owner: HWND) -> bool {
    let mut current = window;
    for _ in 0..16 {
        // SAFETY: reads the owner of a window handle.
        match unsafe { GetWindow(current, GW_OWNER) } {
            Ok(next) if !next.is_invalid() => {
                if next == owner {
                    return true;
                }
                current = next;
            }
            _ => return false,
        }
    }
    false
}

/// The first window above `window` that covers `client`.
fn coverer(window: HWND, client: Rect) -> Option<HWND> {
    let mut current = window;
    for _ in 0..MAX_WINDOWS_ABOVE {
        // SAFETY: walks the z-order from a window handle.
        let Ok(above) = (unsafe { GetWindow(current, GW_HWNDPREV) }) else {
            return None;
        };
        if above.is_invalid() {
            return None;
        }
        current = above;
        // SAFETY: reads states of a window handle.
        let shown = unsafe { IsWindowVisible(above).as_bool() && !IsIconic(above).as_bool() };
        if !shown || cloaked(above) {
            // The cheap checks first: most windows above are hidden.
            continue;
        }
        let style = ex_style(above);
        let read = Above {
            shown: true,
            excluded_from_capture: excluded_from_capture(above),
            fully_transparent: style & WS_EX_LAYERED.0 != 0 && fully_transparent(above),
            own_click_through: style & WS_EX_TRANSPARENT.0 != 0
                && process_of(above) == process_of(window),
            owned: owned_by(above, window),
            frame: frame_rect(above),
        };
        if covers(read, client) {
            return Some(above);
        }
    }
    None
}

/// `WDA_EXCLUDEFROMCAPTURE`: shown on the monitor, absent from every capture.
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

/// Whether `window`'s display affinity keeps it out of every capture.
fn excluded_from_capture(window: HWND) -> bool {
    let mut affinity = 0_u32;
    // SAFETY: a u32 out-value of a window handle.
    let read = unsafe { GetWindowDisplayAffinity(window, &mut affinity) };
    read.is_ok() && affinity == WDA_EXCLUDEFROMCAPTURE
}

/// Whether a layered `window` is drawn with a constant alpha of 0. A window
/// drawn with per-pixel alpha (`UpdateLayeredWindow`) has no such value and
/// counts as drawn.
fn fully_transparent(window: HWND) -> bool {
    let mut alpha = 0_u8;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();
    // SAFETY: out-values of a window handle.
    let read = unsafe {
        GetLayeredWindowAttributes(window, None, Some(&raw mut alpha), Some(&raw mut flags))
    };
    read.is_ok() && flags.contains(LWA_ALPHA) && alpha == 0
}

/// What the capture measures of the shared `window` now; `None` once the
/// window is gone.
pub(crate) fn geometry(window: isize) -> Option<WindowGeometry> {
    let window = HWND(window as *mut c_void);
    // SAFETY: reads states of a window handle.
    if !unsafe { IsWindow(Some(window)) }.as_bool() {
        return None;
    }
    // SAFETY: as above.
    let minimized = unsafe { IsIconic(window) }.as_bool();
    let client = client_rect(window).unwrap_or_default();
    let frame = frame_rect(window).unwrap_or(client);
    Some(WindowGeometry {
        client,
        frame,
        minimized,
        coverer: (!minimized)
            .then(|| coverer(window, client))
            .flatten()
            .map(|above| above.0 as isize),
    })
}

/// A memory DC with a 32-bit top-down DIB of `width` x `height` selected.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: a DIB section and a memory DC this value owns and frees.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            Some(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
                height,
            })
        }
    }

    /// The canvas as a PNG, without its alpha.
    fn png(&self) -> Option<Vec<u8>> {
        let pixels = (self.width * self.height) as usize;
        // SAFETY: the DIB holds `width * height` BGRA pixels while selected.
        let bgra = unsafe { std::slice::from_raw_parts(self.bits, pixels * 4) };
        let rgb: Vec<u8> = bgra
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
            .collect();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
        writer.finish().ok()?;
        Some(out)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: frees what `new` made, after putting the DC's bitmap back.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The thumbnail size of a `width` x `height` source.
fn thumbnail_size(width: i32, height: i32) -> (i32, i32) {
    let longest = width.max(height).max(1);
    let scale = f64::from(THUMBNAIL_SIDE) / f64::from(longest);
    let scale = scale.min(1.0);
    (
        ((f64::from(width) * scale).round() as i32).max(1),
        ((f64::from(height) * scale).round() as i32).max(1),
    )
}

/// Scales `source` (a DC showing `width` x `height` from its origin, or the
/// screen at `origin`) into a thumbnail PNG.
fn shrink(source: HDC, origin: (i32, i32), width: i32, height: i32) -> Option<Vec<u8>> {
    let (thumb_width, thumb_height) = thumbnail_size(width, height);
    let thumb = Canvas::new(thumb_width, thumb_height)?;
    // SAFETY: GDI drawing between two live DCs.
    unsafe {
        SetStretchBltMode(thumb.dc, HALFTONE);
        StretchBlt(
            thumb.dc,
            0,
            0,
            thumb_width,
            thumb_height,
            Some(source),
            origin.0,
            origin.1,
            width,
            height,
            SRCCOPY,
        )
        .as_bool()
        .then_some(())?;
    }
    thumb.png()
}

/// A thumbnail of `window`'s client area; `None` for a minimized window or
/// one that does not draw.
pub(crate) fn window_thumbnail(window: isize) -> Option<Vec<u8>> {
    let window = HWND(window as *mut c_void);
    // SAFETY: reads states of a window handle.
    if unsafe { IsIconic(window).as_bool() || IsHungAppWindow(window).as_bool() } {
        return None;
    }
    let mut client = RECT::default();
    // SAFETY: an out-value of a window handle.
    unsafe { GetClientRect(window, &mut client).ok()? };
    let (width, height) = (client.right, client.bottom);
    if width <= 0 || height <= 0 {
        return None;
    }
    let full = Canvas::new(width, height)?;
    // SAFETY: the window draws its client area into this DC.
    unsafe {
        PrintWindow(
            window,
            full.dc,
            PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT.0 | 1),
        )
        .as_bool()
        .then_some(())?;
    }
    shrink(full.dc, (0, 0), width, height)
}

/// A thumbnail of the desktop inside `desktop`.
pub(crate) fn monitor_thumbnail(desktop: Rect) -> Option<Vec<u8>> {
    // SAFETY: the screen DC is released before returning.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let thumbnail = shrink(
            screen,
            (desktop.left, desktop.top),
            desktop.width(),
            desktop.height(),
        );
        ReleaseDC(None, screen);
        thumbnail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbnail_keeps_the_aspect_inside_the_side() {
        assert_eq!(thumbnail_size(1920, 1080), (240, 135));
        assert_eq!(thumbnail_size(600, 1200), (120, 240));
        assert_eq!(thumbnail_size(100, 50), (100, 50));
        assert_eq!(thumbnail_size(0, 0), (1, 1));
    }

    #[test]
    fn the_listed_monitors_are_numbered_from_one_with_the_primary_first() {
        let found = monitors();
        for (index, each) in found.iter().enumerate() {
            assert_eq!(each.number as usize, index + 1);
        }
        if let Some(first) = found.first() {
            assert!(found.iter().all(|each| each.monitor.desktop.left
                >= first.monitor.desktop.left
                || (first.monitor.desktop.left == 0 && first.monitor.desktop.top == 0)));
        }
    }

    #[test]
    fn this_process_windows_are_never_listed() {
        let own = std::process::id();
        assert!(
            windows()
                .iter()
                .all(|each| process_of(HWND(each.window as *mut c_void)) != own)
        );
    }
}
