#![cfg_attr(not(target_os = "ios"), allow(dead_code))]
//! FT-08: the iOS background-task assertion that keeps a running file transfer alive after
//! the app leaves the screen. The transfer count lives in `hub-app`
//! ([`hub_app::HubApp::begin_attachment_transfer`]); this module installs the platform hook
//! the Swift side implements, and routes the system's expiry back into the app so transfers
//! stop cleanly and their own retry path picks them up on resume.

use std::sync::{Arc, Mutex, PoisonError};

use hub_app::HubApp;

/// The app whose transfers the expiry callback pauses; replaced when the state reopens.
static APP: Mutex<Option<Arc<HubApp>>> = Mutex::new(None);

/// Installs the Swift assertion hook; called when the desktop state opens on iOS.
pub(crate) fn install(app: &Arc<HubApp>) {
    *APP.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(app));
    app.set_attachment_transfer_assertion(|running, _count| {
        // SAFETY: `IOSBackgroundTransfers` in `IOSNativeBridge.swift` defines this C
        // function, hops to the main queue and keeps its own task id.
        unsafe { hub_ios_set_transfer_assertion(u8::from(running)) }
    });
}

unsafe extern "C" {
    /// Begins (`1`) or ends (`0`) the one process-wide background-task assertion.
    fn hub_ios_set_transfer_assertion(active: u8);
}

/// The system's background time ran out (`IOSBackgroundTransfers`' expiry handler): stop the
/// transfers now; their retry book keeps every wait due for the next resume.
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_background_transfer_expired() {
    if let Some(app) = APP.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        app.pause_attachment_transfers();
    }
}
