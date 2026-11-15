use std::fmt;

use hub_crypto::{VaultPassword, VaultProtectorKind, VaultRecordKind};
use hub_store::{StoreError, VaultKey};
use serde::{Serialize, Serializer};
use zeroize::Zeroizing;

use crate::{AppPasswordError, HubApp};

/// The phrase remains zeroizing and Debug-redacted until the IPC serializer needs words.
pub struct RecoveryWords(Zeroizing<String>);

impl fmt::Debug for RecoveryWords {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RecoveryWords([REDACTED])")
    }
}

impl Serialize for RecoveryWords {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let words: Vec<String> = self.0.split_whitespace().map(str::to_owned).collect();
        let words = Zeroizing::new(words);
        words.as_slice().serialize(serializer)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RecoveryWordsError {
    #[error("not_admin_device")]
    NotAdminDevice,
    #[error("root_unavailable")]
    RootUnavailable,
    /// The person declined the host's confirmation.
    #[error("recovery_confirmation_required")]
    ConfirmationRequired,
    /// No app password is set and this host can raise no confirmation of its own: the
    /// person sets an app password first.
    #[error("recovery_password_required")]
    PasswordRequired,
    #[error(transparent)]
    Password(#[from] AppPasswordError),
}

/// What the host's own confirmation of a reveal ended with. The host raises it (a native
/// dialog or a platform prompt), never the webview: no renderer input can assert it (M1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostConfirmation {
    /// The person confirmed in the host's own prompt.
    Confirmed,
    /// The person declined or dismissed it.
    Declined,
    /// This host has no such prompt.
    Unavailable,
}

impl HubApp {
    /// Reads only local metadata. Never decrypts a vault or contacts the keystore.
    #[must_use]
    pub fn recovery_words_available(&self) -> bool {
        self.store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| self.has_local_root(identity.account_id()).unwrap_or(false))
    }

    /// With an app password, every reveal checks a fresh entry, even when the app is already
    /// unlocked. Without one, the platform's user-presence prompt (macOS/iOS) or else the
    /// host's own confirmation (`host_confirmation`, a native dialog) must pass; a host with
    /// neither refuses with [`RecoveryWordsError::PasswordRequired`]. No webview input counts
    /// as a confirmation (M1).
    pub async fn reveal_recovery_words<F, C>(
        &self,
        password: Option<Zeroizing<String>>,
        now_ms: u64,
        presence_reason: &str,
        host_confirmation: F,
    ) -> Result<RecoveryWords, RecoveryWordsError>
    where
        F: FnOnce() -> C,
        C: std::future::Future<Output = HostConfirmation>,
    {
        use RecoveryWordsError::{NotAdminDevice, RootUnavailable};
        let identity = self
            .store()
            .local_identity()
            .map_err(|_| RootUnavailable)?
            .ok_or(NotAdminDevice)?;
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let sealed = self
            .store()
            .vault()
            .load(key)
            .map_err(|error| match error {
                StoreError::VaultNotFound => NotAdminDevice,
                _ => RootUnavailable,
            })?;

        // The host's prompt may wait on the person: it runs before the password lock. A
        // password set meanwhile is still required below.
        if !self.app_password_status()?.password_set() {
            match hub_crypto::vault::user_presence(presence_reason)
                .await
                .map_err(|_| RootUnavailable)?
            {
                hub_crypto::vault::UserPresence::Verified => {}
                hub_crypto::vault::UserPresence::Cancelled => {
                    return Err(RecoveryWordsError::ConfirmationRequired);
                }
                hub_crypto::vault::UserPresence::Unavailable => match host_confirmation().await {
                    HostConfirmation::Confirmed => {}
                    HostConfirmation::Declined => {
                        return Err(RecoveryWordsError::ConfirmationRequired);
                    }
                    HostConfirmation::Unavailable => {
                        return Err(RecoveryWordsError::PasswordRequired);
                    }
                },
            }
        }
        // Serializes password changes with this check and open, without taking any UI/network lock.
        let _operation = self.app_password.operations.lock().await;
        if self.app_password_status()?.password_set() {
            let password = password.as_ref().ok_or(AppPasswordError::CurrentRequired)?;
            self.unlock_with_app_password(identity, VaultPassword::new(password.as_str()), now_ms)
                .await?
                .lock();
        }

        // Open the actual local record; a cached root must never mask a lost/corrupt vault.
        let root = if sealed.protector_kind() == VaultProtectorKind::PasswordArgon2id {
            let password = password.ok_or(RootUnavailable)?;
            let store = std::sync::Arc::clone(&self.store);
            crate::app_password::blocking(move || {
                store.vault().unlock_root_password(
                    key,
                    &VaultPassword::new(password.as_str()),
                    now_ms,
                )
            })
            .await?
            .map_err(|_| RootUnavailable)?
        } else {
            self.store()
                .vault()
                .unlock_root_platform_user(key)
                .await
                .map_err(|_| RootUnavailable)?
        };
        if root.root().account_id() != identity.account_id()
            || self.store().local_identity().map_err(|_| RootUnavailable)? != Some(identity)
        {
            return Err(RootUnavailable);
        }
        Ok(RecoveryWords(root.backup_words()))
    }
}

#[cfg(test)]
mod tests;
