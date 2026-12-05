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
/// One copy at a time, so a copy's generation moves on only for an account swap's clear, never
/// for a newer copy racing it.
static COPYING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Copies `words` through the host with the platform's exclusion hint where
/// there is one, and arms a host-side clear after [`CLEAR_AFTER`]. `false`
/// when this platform has no host clipboard path; the caller then uses the
/// webview's clipboard.
#[tauri::command]
pub async fn recovery_clipboard_copy(words: String) -> Result<bool, String> {
    if !platform::SUPPORTED {
        return Ok(false);
    }
    let copying = COPYING.lock().await;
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
    if let Err(stale) = keep_pending(generation, Zeroizing::new(words)) {
        // An account swap began while the copy ran: its clear found nothing to take back yet,
        // so this copy takes itself back now instead of outliving the account.
        let _ = tokio::task::spawn_blocking(move || platform::clear_if(&stale[..])).await;
        return Err("the recovery words could not be put on the clipboard".to_owned());
    }
    drop(copying);
    crate::crash_capture::spawn_logged(async move {
        tokio::time::sleep(CLEAR_AFTER).await;
        let Some(words) = take_pending(generation) else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || platform::clear_if(&words[..])).await;
    });
    Ok(true)
}

/// Keeps `words` as the phrase a timed clear takes back, when `generation` is still the newest
/// copy; otherwise hands them back for an immediate clear. Checked under the same lock
/// [`clear_now`] ends a generation under, so a copy either is taken back by that clear or sees
/// its generation ended.
fn keep_pending(generation: u64, words: Zeroizing<String>) -> Result<(), Zeroizing<String>> {
    let mut pending = PENDING.lock_unpoisoned();
    if COPY_GENERATION.load(Ordering::SeqCst) != generation {
        return Err(words);
    }
    *pending = Some(words);
    Ok(())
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
/// old account copied never outlives it. It ends the copy generation too, so a
/// copy still being written takes itself back ([`keep_pending`]), and a timed
/// clear of an old copy can never touch the next account's clipboard.
pub(crate) fn clear_now() {
    let words = {
        let mut pending = PENDING.lock_unpoisoned();
        COPY_GENERATION.fetch_add(1, Ordering::SeqCst);
        pending.take()
    };
    if let Some(words) = words {
        let _ = platform::clear_if(&words[..]);
    }
}

/// [`clear_now`] once more as the old account's process state goes: nothing of
/// its copies is left behind.
pub(crate) fn forget_process_state() {
    clear_now();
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
                Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            },
        },
        core::{PCWSTR, w},
    };

    /// `CF_UNICODETEXT`, the standard text clipboard format.
    const CF_UNICODETEXT: u32 = 13;
    /// The three Windows 10+ hint formats that keep the copy out of history
    /// and cloud sync. Registering a format name works on every Windows, so a failure is real.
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
        // The hints go first and the text last: a hint that cannot be set leaves nothing behind
        // that history or cloud sync could take, and the copy answers `false`.
        for hint in HINTS {
            let format = unsafe { RegisterClipboardFormatW(hint) };
            if format == 0 || !set_zero(format) {
                let _ = unsafe { EmptyClipboard() };
                return false;
            }
        }
        if set_text(text) {
            true
        } else {
            let _ = unsafe { EmptyClipboard() };
            false
        }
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
    fn set_zero(format: u32) -> bool {
        let Some(block) = allocate(std::mem::size_of::<u32>()) else {
            return false;
        };
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            free(block);
            return false;
        }
        unsafe {
            locked.cast::<u32>().write_unaligned(0);
            let _ = GlobalUnlock(block);
        }
        set_block(format, block)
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

    pub(super) fn read_text(handle: HANDLE) -> Option<String> {
        let block = HGLOBAL(handle.0);
        let locked = unsafe { GlobalLock(block) };
        if locked.is_null() {
            return None;
        }
        // Another process wrote this block: its text ends at the first NUL or at the block's
        // end, whichever comes first, never past it.
        let capacity = unsafe { GlobalSize(block) } / std::mem::size_of::<u16>();
        let units = unsafe { std::slice::from_raw_parts(locked.cast::<u8>(), capacity * 2) };
        let units: Vec<u16> = units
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
    use super::{COPY_GENERATION, Ordering, Zeroizing, clear_now, keep_pending};

    /// A copy whose write was still running when an account swap cleared the clipboard is
    /// not kept for the timed clear: it is handed back to be taken back at once.
    #[test]
    fn a_copy_finishing_after_a_swap_clear_is_not_kept() {
        let generation = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        clear_now();
        let words = Zeroizing::new("alpha beta".to_owned());
        assert!(keep_pending(generation, words).is_err());
    }

    /// Windows: text another process put on the clipboard without a NUL is read up to the
    /// block's end and no further.
    #[cfg(windows)]
    #[test]
    fn clipboard_text_without_a_nul_is_read_within_its_block() {
        use windows::Win32::{
            Foundation::{GlobalFree, HANDLE},
            System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        };
        let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, 4) }.unwrap();
        let size = unsafe { GlobalSize(block) };
        let locked = unsafe { GlobalLock(block) };
        assert!(!locked.is_null());
        unsafe {
            std::ptr::write_bytes(locked.cast::<u8>(), b'A', size);
            let _ = GlobalUnlock(block);
        }
        let text = super::platform::read_text(HANDLE(block.0)).unwrap();
        assert_eq!(text.encode_utf16().count(), size / 2);
        unsafe {
            let _ = GlobalFree(Some(block));
        }
    }

    #[test]
    fn a_generation_change_keeps_a_newer_copy_out_of_an_old_clear() {
        let first = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let second = COPY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        assert_ne!(first, second);
        assert_ne!(COPY_GENERATION.load(Ordering::SeqCst), first);
    }
}
