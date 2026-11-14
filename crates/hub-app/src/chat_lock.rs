//! #173: chat-lock storage use cases. The lock's rows are device-local (see
//! [`hub_store::chat_locks`]); this module owns the secret code's validation and salted hash, and
//! the app-password check every gate falls back to. The host state that decides whether the Locked
//! chats session is open lives in the desktop crate; nothing here can be asserted by a webview.

use std::collections::BTreeSet;

use hub_core::ids::AccountId;
use hub_crypto::{EntropySource, OsEntropy, VaultPassword, chat_lock_code};
use hub_store::{ChatLockCode, ChatLockSettings, ChatLockTarget, StoreError};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{HubApp, app_password::AppPasswordError};

/// The shortest secret code, after trimming.
pub const CHAT_LOCK_CODE_MIN_CHARS: usize = 4;
/// The longest secret code, after trimming.
pub const CHAT_LOCK_CODE_MAX_CHARS: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum ChatLockError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("the secret code is not 4 to 64 characters")]
    CodeInvalid,
    #[error("the secret code does not match")]
    CodeNoMatch,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    AppPassword(#[from] AppPasswordError),
    #[error("entropy is unavailable")]
    Entropy,
    #[error("the chat-lock code could not be hashed")]
    CodeHash,
}

impl HubApp {
    /// The local account and the chats locked for it; an uninitialized account has none.
    pub fn chat_lock_account(
        &self,
    ) -> Result<(AccountId, BTreeSet<ChatLockTarget>), ChatLockError> {
        let identity = self
            .store()
            .local_identity()
            .map_err(ChatLockError::Store)?
            .ok_or(ChatLockError::AccountNotInitialized)?;
        let targets = self.store().chat_locks().targets(identity.account_id());
        Ok((identity.account_id(), targets))
    }

    /// The account's chat-lock settings, defaulted when absent or unreadable.
    pub fn chat_lock_settings(&self, account_id: AccountId) -> ChatLockSettings {
        self.store().chat_locks().settings(account_id)
    }

    /// Locks `target` for `account_id` at `locked_at_ms`.
    pub fn chat_lock_lock(
        &self,
        account_id: AccountId,
        target: ChatLockTarget,
        locked_at_ms: u64,
    ) -> Result<(), ChatLockError> {
        self.store()
            .chat_locks()
            .lock(account_id, target, locked_at_ms)
            .map_err(ChatLockError::Store)
    }

    /// Unlocks `target` for `account_id`.
    pub fn chat_lock_unlock(
        &self,
        account_id: AccountId,
        target: ChatLockTarget,
    ) -> Result<(), ChatLockError> {
        self.store()
            .chat_locks()
            .unlock(account_id, target)
            .map_err(ChatLockError::Store)
    }

    /// Drops the rows of chats that no longer exist.
    pub fn chat_lock_retain(
        &self,
        account_id: AccountId,
        keep: &BTreeSet<ChatLockTarget>,
    ) -> Result<usize, ChatLockError> {
        self.store()
            .chat_locks()
            .retain(account_id, keep)
            .map_err(ChatLockError::Store)
    }

    /// Replaces the account's chat-lock settings.
    pub fn chat_lock_write_settings(
        &self,
        account_id: AccountId,
        settings: ChatLockSettings,
    ) -> Result<(), ChatLockError> {
        self.store()
            .chat_locks()
            .set_settings(account_id, settings)
            .map_err(ChatLockError::Store)
    }

    /// Normalises `code` (NFC, then trimmed) and hashes it with a fresh salt. The normalised code
    /// is returned so the caller can tell a right entry apart without hashing twice.
    pub fn chat_lock_prepare_code(
        &self,
        code: &str,
    ) -> Result<(ChatLockCode, Zeroizing<String>), ChatLockError> {
        let normalised = Zeroizing::new(normalise_chat_lock_code(code));
        let chars = normalised.chars().count();
        if !(CHAT_LOCK_CODE_MIN_CHARS..=CHAT_LOCK_CODE_MAX_CHARS).contains(&chars) {
            return Err(ChatLockError::CodeInvalid);
        }
        let mut salt = [0_u8; 16];
        OsEntropy
            .fill(&mut salt)
            .map_err(|_| ChatLockError::Entropy)?;
        let hash = chat_lock_code::hash_chat_lock_code(normalised.as_bytes(), &salt)
            .map_err(|_| ChatLockError::CodeHash)?;
        Ok((ChatLockCode { salt, hash }, normalised))
    }

    /// Whether the normalised `code` matches `stored`.
    pub fn chat_lock_code_matches(code: &str, stored: ChatLockCode) -> Result<bool, ChatLockError> {
        let normalised = Zeroizing::new(normalise_chat_lock_code(code));
        chat_lock_code::verify_chat_lock_code(normalised.as_bytes(), &stored.salt, &stored.hash)
            .map_err(|_| ChatLockError::CodeHash)
    }

    /// Checks the app password exactly as a lock-settings change does: only the app password
    /// counts (the duress password is wrong here), under the vault's throttle. Opens nothing.
    pub async fn chat_lock_authorize_password(
        &self,
        password: &str,
        now_ms: u64,
    ) -> Result<(), ChatLockError> {
        self.authorize_lock_change(VaultPassword::new(password), now_ms)
            .await
            .map_err(ChatLockError::AppPassword)
    }

    /// Whether this device has a way through the chat-lock gate: a platform prompt or an app
    /// password.
    pub fn chat_lock_has_method(&self, device_auth: bool) -> Result<bool, ChatLockError> {
        Ok(device_auth
            || self
                .app_password_status()
                .map_err(ChatLockError::AppPassword)?
                .password_set())
    }

    /// Whether an app password is set.
    pub fn chat_lock_app_password_set(&self) -> Result<bool, ChatLockError> {
        self.app_password_status()
            .map(|status| status.password_set())
            .map_err(ChatLockError::AppPassword)
    }
}

/// `code` in Unicode NFC with leading and trailing whitespace removed.
pub fn normalise_chat_lock_code(code: &str) -> String {
    code.nfc().collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_nfc_normalised_and_trimmed_before_length_checks() {
        assert_eq!(normalise_chat_lock_code("  cafe\u{301}  "), "caf\u{e9}");
        // The decomposed and composed spellings of the same code normalise alike.
        assert_eq!(
            normalise_chat_lock_code("cafe\u{301}"),
            normalise_chat_lock_code("caf\u{e9}")
        );
        assert_eq!(normalise_chat_lock_code("  ab  "), "ab");
    }
}
