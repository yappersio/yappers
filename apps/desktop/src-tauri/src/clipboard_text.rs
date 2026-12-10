//! The text on the clipboard, for the text-editing context menu's Paste.
//!
//! The webview's own `navigator.clipboard.readText()` needs a permission a desktop webview may
//! deny or never answer, and the menu's Paste then did nothing. On Windows this command reads
//! the clipboard's Unicode text itself, bounded, on the person's press; other platforms answer
//! `None` and the page uses the webview's clipboard. Nothing is stored or logged here.

/// The most text one paste takes, in UTF-16 units: a bound on what a hostile clipboard owner
/// can make the host copy into the page.
const MAX_UNITS: usize = 1 << 20;

/// The clipboard's text, or `None` when it holds none or this platform has no host path.
#[tauri::command]
pub async fn clipboard_read_text() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(platform::read)
        .await
        .map_err(|_| "clipboard task failed".to_owned())
}

#[cfg(windows)]
mod platform {
    use windows::Win32::{
        Foundation::HGLOBAL,
        System::{
            DataExchange::{
                CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
            },
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        },
    };

    /// `CF_UNICODETEXT`.
    const CF_UNICODETEXT: u32 = 13;

    struct Clipboard;

    impl Drop for Clipboard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    fn open() -> Option<Clipboard> {
        for _ in 0..5 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    pub(super) fn read() -> Option<String> {
        let _clipboard = open()?;
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
            return None;
        }
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
        let block = HGLOBAL(handle.0);
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            return None;
        }
        // Another process wrote this block: its text ends at the first NUL or the block's end.
        let capacity =
            (unsafe { GlobalSize(block) } / std::mem::size_of::<u16>()).min(super::MAX_UNITS);
        let bytes = unsafe { std::slice::from_raw_parts(locked.cast::<u8>(), capacity * 2) };
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let text = String::from_utf16_lossy(&units);
        unsafe {
            let _ = GlobalUnlock(block);
        }
        Some(text)
    }
}

#[cfg(not(windows))]
mod platform {
    pub(super) fn read() -> Option<String> {
        None
    }
}
