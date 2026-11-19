#![cfg_attr(not(target_os = "ios"), allow(dead_code))]
//! FT-08: the iOS background-task assertion that keeps a running file transfer alive after
//! the app leaves the screen. The transfer count lives in `hub-app`
//! ([`hub_app::HubApp::begin_attachment_transfer`]); this module installs the platform hook
//! the Swift side implements, and routes the system's expiry back into the app so transfers
//! stop cleanly and their own retry path picks them up on resume.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use hub_app::HubApp;

/// The app whose transfers the expiry callback pauses; replaced when the state reopens. Held
/// weakly: a swap that drops the account drops its app and closes its store (desktop-host-2 M2).
static APP: Mutex<Weak<HubApp>> = Mutex::new(Weak::new());

/// Points the expiry callback at the account that just opened.
fn remember(app: &Arc<HubApp>) {
    *APP.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(app);
}

/// The app the expiry callback pauses, while its account is still open.
fn current() -> Option<Arc<HubApp>> {
    APP.lock().unwrap_or_else(PoisonError::into_inner).upgrade()
}

/// Installs the Swift assertion hook; called when the desktop state opens on iOS.
pub(crate) fn install(app: &Arc<HubApp>) {
    remember(app);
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
    if let Some(app) = current() {
        app.pause_attachment_transfers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// desktop-host-2 M2: a swap that drops the account drops its app; the expiry callback
    /// never keeps the old account's store open.
    #[test]
    fn the_expiry_callback_never_keeps_a_dropped_account_alive() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        remember(state.app());
        let app = Arc::downgrade(state.app());
        drop(state);
        assert!(
            current().is_none(),
            "the expiry callback still holds the old app"
        );
        assert!(
            app.upgrade().is_none(),
            "the old account's app is still alive"
        );
    }
}
