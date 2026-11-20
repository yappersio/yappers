//! #173: the chat-lock gate's platform user-presence prompt. Windows uses `UserConsentVerifier`
//! (Windows Hello); Apple platforms use the shared vault bridge; Android uses the biometric
//! engine's presence-only prompt. A platform without one falls back to the app password.

#[cfg(windows)]
use crate::windows_presence;

use std::sync::atomic::{AtomicI8, Ordering};

/// The platform's answer for this process: -1 unknown, 0 no, 1 yes. It changes only when the
/// person enrols or removes a device credential, so the settings page asks again.
static AVAILABLE: AtomicI8 = AtomicI8::new(-1);

// A platform without a prompt only ever answers `Unavailable`.
#[cfg_attr(
    not(any(windows, target_os = "android", target_os = "macos", target_os = "ios")),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    Verified,
    Cancelled,
    Unavailable,
}

/// Whether this platform can raise a fresh user-presence prompt, from the process cache.
pub(crate) async fn available() -> bool {
    match AVAILABLE.load(Ordering::Acquire) {
        1 => true,
        0 => false,
        _ => refresh_available().await,
    }
}

/// Asks the platform again and remembers the answer for the process; the settings page calls it.
pub(crate) async fn refresh_available() -> bool {
    let available = platform_available().await;
    AVAILABLE.store(i8::from(available), Ordering::Release);
    available
}

async fn platform_available() -> bool {
    #[cfg(windows)]
    {
        windows_presence::available().await
    }
    #[cfg(target_os = "android")]
    {
        crate::android_background::presence_available()
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // A device with no passcode or biometrics leaves the app password as the only way in.
        hub_crypto::vault::user_presence_available().await
    }
    #[cfg(not(any(windows, target_os = "android", target_os = "macos", target_os = "ios")))]
    {
        false
    }
}

/// A fresh prompt with `reason`; no webview input names its result.
pub(crate) async fn user_presence(reason: &str) -> Presence {
    #[cfg(windows)]
    {
        windows_presence::user_presence(reason).await
    }
    #[cfg(target_os = "android")]
    {
        crate::android_background::presence_prompt(reason).await
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        match hub_crypto::vault::user_presence(reason).await {
            Ok(hub_crypto::vault::UserPresence::Verified) => Presence::Verified,
            Ok(hub_crypto::vault::UserPresence::Cancelled) => Presence::Cancelled,
            Ok(hub_crypto::vault::UserPresence::Unavailable) => Presence::Unavailable,
            Err(_) => Presence::Cancelled,
        }
    }
    #[cfg(not(any(windows, target_os = "android", target_os = "macos", target_os = "ios")))]
    {
        let _ = reason;
        Presence::Unavailable
    }
}
