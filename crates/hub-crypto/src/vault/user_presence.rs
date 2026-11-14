use super::VaultError;

/// The answer of a fresh platform user-authentication prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserPresence {
    /// The person passed the platform's own authentication.
    Verified,
    /// The prompt ran and was refused or cancelled.
    Cancelled,
    /// The platform cannot prompt here.
    Unavailable,
}

/// Fresh platform user authentication, with `reason` shown by the platform prompt.
pub async fn user_presence(reason: &str) -> Result<UserPresence, VaultError> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::ffi::CString;

        let reason = CString::new(reason).map_err(|_| VaultError::ProtectorUnavailable)?;
        unsafe extern "C" {
            fn hub_user_presence(reason: *const std::ffi::c_char) -> std::ffi::c_int;
        }
        // SAFETY: the bridge takes one NUL-terminated string it does not keep and waits for its
        // authentication callback.
        match tokio::task::spawn_blocking(move || unsafe { hub_user_presence(reason.as_ptr()) })
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?
        {
            1 => Ok(UserPresence::Verified),
            2 => Ok(UserPresence::Unavailable),
            _ => Ok(UserPresence::Cancelled),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = reason;
        Ok(UserPresence::Unavailable)
    }
}
