//! The app password and the app lock (test round 1, T30), as Telegram
//! Desktop's local passcode works. hub-app's `app_password.rs` re-seals the
//! device vault; this module holds the lock the UI shows.
//!
//! ## Without a password
//!
//! Nothing here changes the app: the OS keystore opens the device keys, there
//! is no lock and no prompt, and `app_lock`/`app_unlock` answer
//! `app_password_not_set`.
//!
//! ## With a password
//!
//! - The app starts locked with the device keys sealed. `start_network` and
//!   the embedded mailbox wait (the network reports `waiting_for_account`):
//!   nothing connects and no account runtime runs until `app_unlock` opens the
//!   keys, after which everything starts as it does without a password.
//! - `app_lock` locks the UI again, by hand or after the idle minutes the UI
//!   counts. The keys stay open: the network, sync, calls, transfers and the
//!   notifications keep running, and while locked the notifications carry no
//!   content (the UI's notifier follows the lock event).
//! - `app_unlock` checks the password against the sealed vault and re-seals
//!   nothing. Wrong entries back off exponentially, and the backoff survives a
//!   restart: [`AppLockStatusResponse::retry_at_ms`] and the refusals carry
//!   when the next entry is allowed.
//! - Setting, changing or removing the password needs the app unlocked, and
//!   changing or removing it needs the current one. Each is one atomic re-seal
//!   of this device's vault; another device of the account keeps its own
//!   password, or none.
//!
//! Every change goes out as the `app-lock-changed` event
//! (`app_lock_commands.rs`) with the whole [`AppLockStatusResponse`]; its
//! `seq` orders the statuses the UI hears.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use hub_app::{AppPasswordError, HubApp};
use hub_crypto::VaultPassword;
use serde::Serialize;
use zeroize::Zeroizing;

use super::{DesktopState, DesktopStateError, now_ms};

/// The longest app password, in UTF-8 bytes.
pub(crate) const MAX_APP_PASSWORD_BYTES: usize = 1024;

/// The UI lock, and the order of its changes.
pub(super) struct DesktopAppLock {
    locked: AtomicBool,
    seq: AtomicU64,
}

impl DesktopAppLock {
    /// A process with an app password set starts locked.
    pub(super) fn open(app: &HubApp) -> Self {
        let locked = app
            .app_password_status()
            .is_ok_and(|status| status.password_set());
        Self {
            locked: AtomicBool::new(locked),
            seq: AtomicU64::new(0),
        }
    }

    fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::Release);
        self.seq.fetch_add(1, Ordering::AcqRel);
    }
}

/// The app password and lock as the UI shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppLockStatusResponse {
    /// This device's keys are sealed with an app password.
    password_set: bool,
    /// The UI is locked: it shows the password prompt and no content.
    locked: bool,
    /// The password was not entered since the app started: nothing connects
    /// until `app_unlock`. Implies `locked`.
    keys_sealed: bool,
    /// Before this Unix millisecond a password entry is refused as backed off;
    /// `null` when there is no backoff.
    retry_at_ms: Option<u64>,
    /// Grows with every change in this process: of two statuses, the one with
    /// the higher `seq` is newer.
    seq: u64,
}

/// Why an app password or lock command was refused, beside the shared errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppLockErrorKind {
    /// No app password is set: there is nothing to unlock, lock, change or
    /// remove.
    NotSet,
    /// A password is set: changing it needs the current one.
    CurrentRequired,
    PasswordEmpty,
    /// Longer than [`MAX_APP_PASSWORD_BYTES`].
    PasswordTooLong,
    /// The password is wrong; the next entry waits until `retry_at_ms`.
    Wrong {
        retry_at_ms: u64,
    },
    /// Entries are backed off until `retry_at_ms`.
    Throttled {
        retry_at_ms: u64,
    },
    /// The app is locked: unlock it first. A device command answers this too
    /// while the device keys are still sealed.
    Locked,
    /// There is no account on this device yet.
    NoAccount,
    /// The OS keystore cannot seal or open the device vault now; the vault
    /// stays as it was.
    KeystoreUnavailable,
    KeystoreFailed,
    /// The device vault changed meanwhile; read the status again.
    Conflict,
    Failed,
}

impl AppLockErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotSet => "app_password_not_set",
            Self::CurrentRequired => "app_password_current_required",
            Self::PasswordEmpty => "app_password_empty",
            Self::PasswordTooLong => "app_password_too_long",
            Self::Wrong { .. } => "app_password_wrong",
            Self::Throttled { .. } => "app_password_throttled",
            Self::Locked => "app_locked",
            Self::NoAccount => "app_password_no_account",
            Self::KeystoreUnavailable => "app_password_keystore_unavailable",
            Self::KeystoreFailed => "app_password_keystore_failed",
            Self::Conflict => "app_password_conflict",
            Self::Failed => "app_password_failed",
        }
    }

    /// When the next password entry is allowed, for the refusals that name it.
    pub(crate) const fn retry_at_ms(self) -> Option<u64> {
        match self {
            Self::Wrong { retry_at_ms } | Self::Throttled { retry_at_ms } => Some(retry_at_ms),
            _ => None,
        }
    }
}

impl DesktopState {
    pub fn app_lock_status(&self) -> Result<AppLockStatusResponse, DesktopStateError> {
        // Read before the flags: a change racing this read shows up in a
        // later status with a higher `seq`, never with an old one.
        let seq = self.app_lock.seq.load(Ordering::Acquire);
        let status = match self.app.app_password_status() {
            Ok(status) => Some(status),
            Err(AppPasswordError::AccountNotInitialized) => None,
            Err(error) => return Err(map_app_password_error(error)),
        };
        let password_set = status.is_some_and(|status| status.password_set());
        let keys_sealed = status.is_some_and(|status| status.keys_sealed());
        Ok(AppLockStatusResponse {
            password_set,
            locked: password_set && (keys_sealed || self.app_lock.locked.load(Ordering::Acquire)),
            keys_sealed,
            retry_at_ms: status
                .map(|status| status.retry_not_before_ms())
                .filter(|retry_at_ms| *retry_at_ms != 0),
            seq,
        })
    }

    /// Locks the UI. The keys stay open and everything keeps running.
    pub fn app_lock(&self) -> Result<AppLockStatusResponse, DesktopStateError> {
        self.require_app_password()?;
        self.app_lock.set_locked(true);
        self.app_lock_status()
    }

    /// Checks `password` and unlocks the UI. The second value is `true` when
    /// this entry opened the sealed keys of a fresh start: the caller then
    /// starts the network, which waited for them.
    pub async fn app_unlock(
        &self,
        password: String,
    ) -> Result<(AppLockStatusResponse, bool), DesktopStateError> {
        let password = app_password_input(password)?;
        let keys_sealed = self.require_app_password()?.keys_sealed();
        self.app
            .unlock_app_password(password, now_ms()?)
            .await
            .map_err(map_app_password_error)?;
        self.app_lock.set_locked(false);
        if keys_sealed {
            // The embedded mailbox waited for the keys with the network,
            // which it configures (see `ensure_embedded_mailbox_for_generation`).
            let _ = self.ensure_embedded_mailbox().await;
        }
        Ok((self.app_lock_status()?, keys_sealed))
    }

    /// Seals the device keys with `new_password`, or changes the password
    /// from `current_password`. The app stays unlocked.
    pub async fn app_password_set(
        &self,
        current_password: Option<String>,
        new_password: String,
    ) -> Result<AppLockStatusResponse, DesktopStateError> {
        let current_password = current_password.map(app_password_input).transpose()?;
        let new_password = app_password_input(new_password)?;
        self.require_app_unlocked()?;
        self.app
            .set_app_password(current_password, new_password, now_ms()?)
            .await
            .map_err(map_app_password_error)?;
        self.app_lock.set_locked(false);
        self.app_lock_status()
    }

    /// Seals the device keys back to the OS keystore once `current_password`
    /// is checked: the app then works as it does without a password.
    pub async fn app_password_remove(
        &self,
        current_password: String,
    ) -> Result<AppLockStatusResponse, DesktopStateError> {
        let current_password = app_password_input(current_password)?;
        self.require_app_unlocked()?;
        self.app
            .remove_app_password(current_password, now_ms()?)
            .await
            .map_err(map_app_password_error)?;
        self.app_lock.set_locked(false);
        self.app_lock_status()
    }

    /// True while an app password is set and was not entered since the app
    /// started: the network and the embedded mailbox wait for it.
    pub(super) fn app_password_keys_sealed(&self) -> bool {
        self.app
            .app_password_status()
            .is_ok_and(|status| status.keys_sealed())
    }

    /// Marks an app password set at account creation or import: the order of
    /// the lock statuses moves on, and the app stays unlocked.
    pub(super) fn app_password_created(&self) {
        self.app_lock.set_locked(false);
    }

    fn require_app_password(&self) -> Result<hub_app::AppPasswordStatus, DesktopStateError> {
        let status = self
            .app
            .app_password_status()
            .map_err(map_app_password_error)?;
        if status.password_set() {
            Ok(status)
        } else {
            Err(DesktopStateError::AppLock(AppLockErrorKind::NotSet))
        }
    }

    fn require_app_unlocked(&self) -> Result<(), DesktopStateError> {
        if self.app_lock_status()?.locked {
            Err(DesktopStateError::AppLock(AppLockErrorKind::Locked))
        } else {
            Ok(())
        }
    }
}

/// An app password as a command takes it: not empty and at most
/// [`MAX_APP_PASSWORD_BYTES`]. Used as typed, without normalization.
pub(super) fn app_password_input(value: String) -> Result<VaultPassword, DesktopStateError> {
    let mut value = Zeroizing::new(value);
    if value.is_empty() {
        return Err(DesktopStateError::AppLock(AppLockErrorKind::PasswordEmpty));
    }
    if value.len() > MAX_APP_PASSWORD_BYTES {
        return Err(DesktopStateError::AppLock(
            AppLockErrorKind::PasswordTooLong,
        ));
    }
    Ok(VaultPassword::new(std::mem::take(&mut *value)))
}

pub(super) fn map_app_password_error(error: AppPasswordError) -> DesktopStateError {
    DesktopStateError::AppLock(match error {
        AppPasswordError::AccountNotInitialized => AppLockErrorKind::NoAccount,
        AppPasswordError::NotSet => AppLockErrorKind::NotSet,
        AppPasswordError::CurrentRequired => AppLockErrorKind::CurrentRequired,
        AppPasswordError::Wrong { retry_at_ms } => AppLockErrorKind::Wrong { retry_at_ms },
        AppPasswordError::Throttled { retry_at_ms } => AppLockErrorKind::Throttled { retry_at_ms },
        AppPasswordError::KeystoreUnavailable => AppLockErrorKind::KeystoreUnavailable,
        AppPasswordError::KeystoreFailed => AppLockErrorKind::KeystoreFailed,
        AppPasswordError::Conflict => AppLockErrorKind::Conflict,
        AppPasswordError::WorkerStopped
        | AppPasswordError::Unlock(_)
        | AppPasswordError::Vault(_)
        | AppPasswordError::Store(_) => AppLockErrorKind::Failed,
    })
}

#[cfg(test)]
mod tests;
