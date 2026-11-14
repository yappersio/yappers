//! #173: the chat-lock gate's platform user-presence prompt. Windows uses `UserConsentVerifier`
//! (Windows Hello); Apple platforms use the shared vault bridge; Android uses the biometric
//! engine's presence-only prompt. A platform without one falls back to the app password.

#[cfg(windows)]
use crate::windows_presence;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    Verified,
    Cancelled,
    Unavailable,
}

/// Whether this platform can raise a fresh user-presence prompt.
pub(crate) async fn available() -> bool {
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
        // The platform always has the API; whether a device credential is configured is known
        // when the prompt runs, and an unavailable prompt falls back to the app password.
        true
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
