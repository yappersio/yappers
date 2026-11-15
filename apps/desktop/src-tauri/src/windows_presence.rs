//! #173: Windows Hello for the chat-lock gate, through the `windows` crate the desktop app
//! already builds with. A desktop (unpackaged) app has no core window, so the supported call is
//! `IUserConsentVerifierInterop::RequestVerificationForWindowAsync` with the main window's HWND.
//! `UserConsentVerifier` prompts for the device's own authentication and returns nothing but its
//! result; no key is involved and no webview input can assert it.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::{IUserConsentVerifierInterop, RoGetActivationFactory};
use windows::core::HSTRING;
use windows_future::IAsyncOperation;

use crate::presence::Presence;

/// The main window's raw handle, set once at startup; 0 while there is none.
static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Remembers the main window the Hello prompt belongs to.
pub(crate) fn set_main_window(hwnd: isize) {
    MAIN_WINDOW.store(hwnd, Ordering::Release);
}

fn main_window() -> Option<HWND> {
    let raw = MAIN_WINDOW.load(Ordering::Acquire);
    (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
}

pub(crate) async fn available() -> bool {
    match UserConsentVerifier::CheckAvailabilityAsync() {
        Ok(operation) => matches!(
            operation.await,
            Ok(UserConsentVerifierAvailability::Available)
        ),
        Err(_) => false,
    }
}

/// Starts the Hello prompt for `hwnd`; the activation factory stays on this worker and never
/// crosses an await, because it is not `Send`.
fn request_verification(
    hwnd: HWND,
    reason: &str,
) -> Option<IAsyncOperation<UserConsentVerificationResult>> {
    let factory: IUserConsentVerifierInterop = unsafe {
        RoGetActivationFactory(&HSTRING::from(
            "Windows.Security.Credentials.UI.UserConsentVerifier",
        ))
    }
    .ok()?;
    unsafe { factory.RequestVerificationForWindowAsync(hwnd, &HSTRING::from(reason)) }.ok()
}

pub(crate) async fn user_presence(reason: &str) -> Presence {
    let Some(hwnd) = main_window() else {
        return Presence::Unavailable;
    };
    let Some(operation) = request_verification(hwnd, reason) else {
        return Presence::Unavailable;
    };
    match operation.await {
        Ok(result) if result == UserConsentVerificationResult::Verified => Presence::Verified,
        Ok(result) if result == UserConsentVerificationResult::Canceled => Presence::Cancelled,
        // A device that is absent, busy, or configured out of the prompt cannot authenticate.
        Ok(_) => Presence::Unavailable,
        // The await broke: the device has no working Hello, so fall back to the app password.
        Err(_) => Presence::Unavailable,
    }
}
