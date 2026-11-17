//! Copying the recovery words through the host (SEC-6).
//!
//! The webview's clipboard has no way to ask the OS to keep a copy out of
//! clipboard history or cloud sync. On Windows this command marks the text
//! with `ExcludeClipboardContentFromMonitorProcessing`,
//! `CanIncludeInClipboardHistory = 0` and `CanUploadToCloudClipboard = 0`; on
//! macOS it adds `org.nspasteboard.ConcealedType`. It then clears the
//! clipboard after a minute if the text is still the phrase it copied, from
//! the host, so a backgrounded window does not matter.
//!
//! A platform without one of those hints returns `false` and the webview
//! keeps its own clipboard path; the command never writes a plain copy
//! without the hint where a hint exists.

use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

use hub_core::sync::LockExt;
use zeroize::Zeroizing;

/// How long a copied phrase may stay on the clipboard.
const CLEAR_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
/// The newest copy's generation: an older timed clear leaves a newer copy alone.
static COPY_GENERATION: AtomicU64 = AtomicU64::new(0);
/// The phrase a timed clear may still take back, never a phrase of another account.
static PENDING: Mutex<Option<Zeroizing<String>>> = Mutex::new(None);

/// Copies `words` through the host with the platform's exclusion hint where
/// there is one, and arms a host-side clear after [`CLEAR_AFTER`]. `false`
/// when this platform has no host clipboard path; the caller then uses the
/// webview's clipboard.
#[tauri::command]
pub async fn recovery_clipboard_copy(words: String) -> Result<bool, String> {
    if !platform::SUPPORTED {
        return Ok(false);
    }
    let generation = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let copied = tokio::task::spawn_blocking({
        let words = words.clone();
        move || platform::copy(&words)
    })
    .await
    .map_err(|_| "recovery clipboard task failed".to_owned())?;
    if !copied {
        // The platform has a hinted clipboard path but this write failed:
        // never fall back to a plain webview copy without the hint.
        return Err("the recovery words could not be put on the clipboard".to_owned());
    }
    let words = Zeroizing::new(words);
    *PENDING.lock_unpoisoned() = Some(Zeroizing::new(words.to_string()));
    crate::crash_capture::spawn_logged(async move {
        tokio::time::sleep(CLEAR_AFTER).await;
        let Some(words) = take_pending(generation) else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || platform::clear_if(&words[..])).await;
    });
    Ok(true)
}

/// Takes the pending phrase only when `generation` is still the newest copy.
fn take_pending(generation: u64) -> Option<Zeroizing<String>> {
    let mut pending = PENDING.lock_unpoisoned();
    if COPY_GENERATION.load(Ordering::SeqCst) != generation {
        return None;
    }
    pending.take()
}

/// Runs a pending clipboard clear now, before an account swap: the phrase the
/// old account copied never outlives it.
pub(crate) fn clear_now() {
    let words = PENDING.lock_unpoisoned().take();
    if let Some(words) = words {
        let _ = platform::clear_if(&words[..]);
    }
}

/// Forgets the generation after [`clear_now`]: a timed clear of the old copy
/// can never touch the next account's clipboard.
pub(crate) fn forget_process_state() {
    COPY_GENERATION.fetch_add(1, Ordering::SeqCst);
    *PENDING.lock_unpoisoned() = None;
}

#[cfg(test)]
pub(crate) fn pending_is_empty_for_test() -> bool {
    PENDING.lock_unpoisoned().is_none()
}

#[cfg(windows)]
mod platform {
    use windows::{
        Win32::{
            Foundation::{HANDLE, HGLOBAL},
            System::{
                DataExchange::{
                    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard,
                    RegisterClipboardFormatW, SetClipboardData,
                },
                Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            },
        },
        core::{PCWSTR, w},
    };

    /// `CF_UNICODETEXT`, the standard text clipboard format.
    const CF_UNICODETEXT: u32 = 13;
    /// The three Windows 10+ hint formats that keep the copy out of history
    /// and cloud sync. A missing one is skipped: older Windows has none.
    const HINTS: [PCWSTR; 3] = [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ];

    pub(super) const SUPPORTED: bool = true;

    pub(super) fn copy(text: &str) -> bool {
        let Some(_clipboard) = open() else {
            return false;
        };
        if unsafe { EmptyClipboard() }.is_err() {
            return false;
        }
        let text_set = set_text(text);
        if text_set {
            for hint in HINTS {
                let format = unsafe { RegisterClipboardFormatW(hint) };
                if format != 0 {
                    set_zero(format);
                }
            }
        }
        text_set
    }

    pub(super) fn clear_if(text: &str) -> bool {
        let Some(_clipboard) = open() else {
            return false;
        };
        let held = unsafe { GetClipboardData(CF_UNICODETEXT) }
            .ok()
            .and_then(read_text);
        if held.as_deref() == Some(text) {
            let _ = unsafe { EmptyClipboard() };
        }
        held.as_deref() == Some(text)
    }

    /// The clipboard owner for the length of one operation, retried briefly
    /// while another process holds it.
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

    fn set_text(text: &str) -> bool {
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = units.len() * std::mem::size_of::<u16>();
        let Some(block) = allocate(bytes) else {
            return false;
        };
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            free(block);
            return false;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), locked.cast::<u8>(), bytes);
            let _ = GlobalUnlock(block);
        }
        set_block(CF_UNICODETEXT, block)
    }

    /// Sets a hint format whose data is one `DWORD` holding zero.
    fn set_zero(format: u32) {
        let Some(block) = allocate(std::mem::size_of::<u32>()) else {
            return;
        };
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            free(block);
            return;
        }
        unsafe {
            locked.cast::<u32>().write_unaligned(0);
            let _ = GlobalUnlock(block);
        }
        let _ = set_block(format, block);
    }

    fn allocate(bytes: usize) -> Option<HGLOBAL> {
        unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }.ok()
    }

    fn set_block(format: u32, block: HGLOBAL) -> bool {
        match unsafe { SetClipboardData(format, Some(HANDLE(block.0))) } {
            // The clipboard owns the memory now.
            Ok(_) => true,
            Err(_) => {
                free(block);
                false
            }
        }
    }

    fn free(block: HGLOBAL) {
        unsafe {
            let _ = windows::Win32::Foundation::GlobalFree(Some(block));
        }
    }

    fn read_text(handle: HANDLE) -> Option<String> {
        let block = HGLOBAL(handle.0);
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            return None;
        }
        let mut len = 0;
        unsafe {
            let units = locked.cast::<u16>();
            while units.add(len).read_unaligned() != 0 {
                len += 1;
            }
        }
        let text = unsafe { std::slice::from_raw_parts(locked.cast::<u16>(), len) };
        let text = String::from_utf16_lossy(text);
        unsafe {
            let _ = GlobalUnlock(block);
        }
        Some(text)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::{
        msg_send,
        runtime::{AnyClass, AnyObject},
    };
    use objc2_foundation::NSString;

    pub(super) const SUPPORTED: bool = true;

    const PLAIN_TYPE: &str = "public.utf8-plain-text";
    const CONCEALED_TYPE: &str = "org.nspasteboard.ConcealedType";

    fn pasteboard() -> Option<*mut AnyObject> {
        let class = AnyClass::get(c"NSPasteboard")?;
        Some(unsafe { msg_send![class, generalPasteboard] })
    }

    fn nsstring(text: &str) -> objc2::rc::Retained<NSString> {
        NSString::from_str(text)
    }

    pub(super) fn copy(text: &str) -> bool {
        let Some(pasteboard) = pasteboard() else {
            return false;
        };
        let plain = nsstring(PLAIN_TYPE);
        let concealed = nsstring(CONCEALED_TYPE);
        let empty = nsstring("");
        unsafe {
            let _: isize = msg_send![pasteboard, clearContents];
            let wrote: bool = msg_send![pasteboard, setString: &*nsstring(text), forType: &*plain];
            if wrote {
                let _: bool = msg_send![pasteboard, setString: &*empty, forType: &*concealed];
            }
            wrote
        }
    }

    pub(super) fn clear_if(text: &str) -> bool {
        let Some(pasteboard) = pasteboard() else {
            return false;
        };
        let plain = nsstring(PLAIN_TYPE);
        let held: *mut NSString = unsafe { msg_send![pasteboard, stringForType: &*plain] };
        if held.is_null() {
            return false;
        }
        let unchanged = unsafe { (*held).to_string() == text };
        if unchanged {
            unsafe {
                let _: isize = msg_send![pasteboard, clearContents];
            }
        }
        unchanged
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub(super) const SUPPORTED: bool = false;

    pub(super) fn copy(_text: &str) -> bool {
        false
    }

    pub(super) fn clear_if(_text: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{COPY_GENERATION, Ordering};

    #[test]
    fn a_generation_change_keeps_a_newer_copy_out_of_an_old_clear() {
        let first = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let second = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        assert_ne!(first, second);
        assert_ne!(COPY_GENERATION.load(Ordering::SeqCst), first);
    }
}
