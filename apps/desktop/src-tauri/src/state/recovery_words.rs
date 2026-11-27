use hub_app::{HostConfirmation, RecoveryWords, RecoveryWordsError};
use zeroize::Zeroizing;

use super::{DesktopState, DesktopStateError, app_lock, now_ms};
use crate::command_error::CommandError;

impl DesktopState {
    pub fn recovery_words_available(&self) -> bool {
        self.ready_account().is_ok() && self.app.recovery_words_available()
    }

    /// M1: `host_confirmation` is the host's own prompt (a native dialog), raised only when no
    /// app password is set and the platform has no user-presence prompt of its own.
    pub async fn reveal_recovery_words<F, C>(
        &self,
        password: Option<String>,
        presence_reason: &str,
        host_confirmation: F,
    ) -> Result<RecoveryWords, CommandError>
    where
        F: FnOnce() -> C,
        C: std::future::Future<Output = HostConfirmation>,
    {
        let password = password.map(Zeroizing::new);
        let locks = self.app_lock.locks();
        self.require_app_unlocked().map_err(CommandError::from)?;
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::DeviceAdminUnavailable)
            .await
            .map_err(CommandError::from)?;
        let words = self
            .app
            .reveal_recovery_words(
                password,
                now_ms().map_err(CommandError::from)?,
                presence_reason,
                host_confirmation,
            )
            .await
            .map_err(|error| match error {
                RecoveryWordsError::NotAdminDevice => CommandError::from_code("not_admin_device"),
                RecoveryWordsError::RootUnavailable => CommandError::from_code("root_unavailable"),
                RecoveryWordsError::ConfirmationRequired => {
                    CommandError::from_code("recovery_confirmation_required")
                }
                RecoveryWordsError::PasswordRequired => {
                    CommandError::from_code("recovery_password_required")
                }
                RecoveryWordsError::Password(error) => {
                    CommandError::from(app_lock::map_app_password_error(error))
                }
            })?;
        let _operation = self.operations.write().await;
        self.require_app_unlocked().map_err(CommandError::from)?;
        if self.app_lock.locks() != locks {
            return Err(CommandError::from_code("app_locked"));
        }
        if !self.device_unlock_binding_is_current(&binding) {
            return Err(CommandError::from_code("root_unavailable"));
        }
        Ok(words)
    }
}
