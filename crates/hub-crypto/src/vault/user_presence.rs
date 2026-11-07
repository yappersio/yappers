use super::VaultError;

/// Fresh platform user authentication for revealing recovery words. `false` means the
/// platform cannot prompt: a caller must then enforce an explicit UI confirmation.
pub async fn recovery_user_presence() -> Result<bool, VaultError> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        unsafe extern "C" {
            fn hub_recovery_user_presence() -> std::ffi::c_int;
        }
        // SAFETY: the bridge takes no pointers and waits for its authentication callback.
        match tokio::task::spawn_blocking(|| unsafe { hub_recovery_user_presence() })
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?
        {
            1 => Ok(true),
            2 => Ok(false),
            _ => Err(VaultError::UnlockFailed),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    Ok(false)
}
