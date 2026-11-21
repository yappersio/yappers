//! Keeps a shown secret out of screenshots and screen capture where the OS allows it.
//!
//! Two secrets are ever on screen: a device pairing code (`show_pairing_code`) and the recovery
//! words (onboarding's backup and the Settings reveal, which call [`recovery_words_capture`]).
//! While either shows, the main window is excluded from capture on Windows and macOS, Android's
//! window is secure and iOS covers its app-switcher snapshot. The exclusion ends only when no
//! secret shows, so ending one never uncovers the other.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::AppHandle;

/// A secret the window may show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Secret {
    PairingCode,
    RecoveryWords,
}

static PAIRING_CODE: AtomicBool = AtomicBool::new(false);
static RECOVERY_WORDS: AtomicBool = AtomicBool::new(false);

fn flag(secret: Secret) -> &'static AtomicBool {
    match secret {
        Secret::PairingCode => &PAIRING_CODE,
        Secret::RecoveryWords => &RECOVERY_WORDS,
    }
}

/// Records whether `secret` is on screen.
pub(crate) fn set_shown(secret: Secret, shown: bool) {
    flag(secret).store(shown, Ordering::SeqCst);
}

/// Whether any secret is on screen.
pub(crate) fn any_shown() -> bool {
    PAIRING_CODE.load(Ordering::SeqCst) || RECOVERY_WORDS.load(Ordering::SeqCst)
}

/// Excludes the desktop window from capture while any secret shows, and lets it be captured
/// again once none does. Phones follow [`crate::mirror_privacy_cover`], which reads
/// [`any_shown`] itself.
pub(crate) fn apply_desktop(app: &AppHandle) {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(window) = tauri::Manager::get_webview_window(app, "main") {
        let _ = window.set_content_protected(any_shown());
    }
    let _ = app;
}

/// Forgets every shown secret: an account swap reloads the page, whose views never get to say
/// they closed.
pub(crate) fn forget(app: &AppHandle) {
    set_shown(Secret::PairingCode, false);
    set_shown(Secret::RecoveryWords, false);
    apply_desktop(app);
}

/// The recovery words are on screen (`shown`) or have left it. It reveals nothing, so it is
/// allowed while the app is locked: the lock itself takes the words off screen.
#[tauri::command]
pub fn recovery_words_capture(shown: bool, app: AppHandle) {
    set_shown(Secret::RecoveryWords, shown);
    apply_desktop(&app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let covered = crate::account_host::current(&app).is_some_and(|state| {
            state
                .app_lock_status()
                .is_ok_and(|status| status.password_set())
                || state.chat_lock_session_open()
        });
        crate::mirror_privacy_cover(covered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test owns the process-wide flags, so no parallel test sees them half set.
    #[test]
    fn a_secret_stays_covered_until_every_secret_is_gone() {
        set_shown(Secret::PairingCode, false);
        set_shown(Secret::RecoveryWords, false);
        assert!(!any_shown());

        set_shown(Secret::RecoveryWords, true);
        assert!(any_shown(), "the recovery words alone are covered");
        set_shown(Secret::PairingCode, true);
        set_shown(Secret::PairingCode, false);
        assert!(
            any_shown(),
            "ending the pairing code keeps the words covered"
        );
        set_shown(Secret::RecoveryWords, false);
        assert!(!any_shown());

        set_shown(Secret::PairingCode, true);
        set_shown(Secret::RecoveryWords, true);
        set_shown(Secret::PairingCode, false);
        set_shown(Secret::RecoveryWords, false);
        assert!(!any_shown(), "nothing shown, nothing covered");
    }
}
