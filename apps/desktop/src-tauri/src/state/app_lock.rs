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
//!   password, or none. A lock made while a password is set or changed stays:
//!   the change finishing never opens the app again.
//!
//! Every change goes out as the `app-lock-changed` event
//! (`app_lock_commands.rs`) with the whole [`AppLockStatusResponse`]; its
//! `seq` orders the statuses the UI hears.
//!
//! ## The deadhand (test round 1, T44)
//!
//! The deadhand's triggers need the password (see `state/deadhand.rs`). At
//! an unlock the duress password answers [`AppUnlock::Duress`] and opens
//! nothing: the command wipes and restarts. Removing the password turns
//! every trigger off first, and the password cannot become the duress one.
//! A lock records the moment the app stopped being unlocked, which the
//! inactivity timer counts from.

use hub_core::sync::LockExt;
use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use hub_app::{AppPasswordEntry, AppPasswordError, HubApp};
use hub_crypto::VaultPassword;
use serde::Serialize;
use zeroize::Zeroizing;

use super::{DesktopState, DesktopStateError, deadhand::DeadhandErrorKind, now_ms};

/// The longest app password, in UTF-8 bytes.
pub(crate) const MAX_APP_PASSWORD_BYTES: usize = 1024;

/// The UI lock, and the order of its changes.
pub(super) struct DesktopAppLock {
    state: Mutex<LockState>,
    seq: AtomicU64,
}

struct LockState {
    locked: bool,
    /// Every lock of this process counts: a password change that began
    /// before the newest lock leaves it in place.
    locks: u64,
}

impl DesktopAppLock {
    /// A process with an app password set starts locked.
    pub(super) fn open(app: &HubApp) -> Self {
        let locked = app
            .app_password_status()
            .is_ok_and(|status| status.password_set());
        Self {
            state: Mutex::new(LockState { locked, locks: 0 }),
            seq: AtomicU64::new(0),
        }
    }

    fn state(&self) -> MutexGuard<'_, LockState> {
        self.state.lock_unpoisoned()
    }

    fn locked(&self) -> bool {
        self.state().locked
    }

    fn set_locked(&self, locked: bool) {
        let mut state = self.state();
        state.locked = locked;
        if locked {
            state.locks = state.locks.wrapping_add(1);
        }
        self.seq.fetch_add(1, Ordering::AcqRel);
    }

    /// How many locks this process made so far: a password change takes it
    /// before it checks that the app is unlocked.
    pub(super) fn locks(&self) -> u64 {
        self.state().locks
    }

    /// Ends a password change that began after `locks` locks: the app is
    /// unlocked unless a lock was made since, which stays (IPC-01). The order
    /// moves on either way, as the password changed.
    fn settle_password_change(&self, locks: u64) {
        let mut state = self.state();
        if state.locks == locks {
            state.locked = false;
        }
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

impl AppLockStatusResponse {
    /// The UI is locked (the background notifier hides the content then).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) const fn locked(&self) -> bool {
        self.locked
    }

    /// An app password is set: the app lock is on (L10's privacy cover follows it).
    pub(crate) const fn password_set(&self) -> bool {
        self.password_set
    }
}

/// What a password entry at an unlock did.
#[derive(Debug)]
pub(crate) enum AppUnlock {
    /// The app password: the UI is unlocked. `keys_opened` when this entry
    /// opened the sealed keys of a fresh start: the caller then starts the
    /// network, which waited for them.
    Unlocked {
        status: AppLockStatusResponse,
        keys_opened: bool,
    },
    /// The deadhand's duress password: nothing was opened, and the caller
    /// wipes this device ([`DesktopState::deadhand_wipe`]) and restarts.
    Duress,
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
    UnreadablePayload,
    /// The device vault changed meanwhile; read the status again.
    Conflict,
    /// The new app password is the duress password.
    SameAsDuress,
    /// An account restore is still finishing; the device keys stay as they
    /// are until it does.
    RestorePending,
    /// Authenticated activity could not be saved; the timer must not forget this unlock.
    ActivityNotSaved,
    /// A deadhand command's own refusal (`state/deadhand.rs`).
    Deadhand(DeadhandErrorKind),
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
            Self::UnreadablePayload => "store_corrupt",
            Self::Conflict => "app_password_conflict",
            Self::SameAsDuress => "app_password_same_as_duress",
            Self::RestorePending => "app_password_restore_pending",
            Self::ActivityNotSaved => "app_password_activity_not_saved",
            Self::Deadhand(kind) => kind.code(),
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
            locked: password_set && (keys_sealed || self.app_lock.locked()),
            keys_sealed,
            retry_at_ms: status
                .map(|status| status.retry_not_before_ms())
                .filter(|retry_at_ms| *retry_at_ms != 0),
            seq,
        })
    }

    /// Locks the UI. The keys stay open and everything keeps running. An
    /// unlocked app's lock is the last presence the inactivity timer counts
    /// from.
    pub fn app_lock(&self) -> Result<AppLockStatusResponse, DesktopStateError> {
        let status = self.require_app_password()?;
        if !status.keys_sealed() && !self.app_lock.locked() {
            self.record_deadhand_presence(now_ms());
            self.unlocked_presence();
        }
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let pending_local_restore = match account {
            super::StartupAccount::Ready(identity) => {
                self.app.account_restore_status().is_ok_and(|status| {
                    status.is_some_and(|status| {
                        status.phase != hub_app::AccountRestorePhase::Ready
                            && super::restore_identity_matches(&status, identity)
                    })
                })
            }
            _ => false,
        };
        if matches!(account, super::StartupAccount::Restoring(_)) || pending_local_restore {
            self.app.lock_pending_account_restore();
            self.begin_network_generation();
        }
        self.cancel_open_pairing_invitation();
        self.app.close_app_password_root();
        self.app_lock.set_locked(true);
        self.stop_voice_test();
        // #173 D5: locking the app closes the Locked chats session too.
        self.chat_lock.close();
        self.deadhand_wake();
        self.app_lock_status()
    }

    /// Checks `password` and unlocks the UI; the duress password unlocks
    /// nothing (see [`AppUnlock`]).
    pub(crate) async fn app_unlock(
        &self,
        password: String,
    ) -> Result<AppUnlock, DesktopStateError> {
        let password = app_password_input(password)?;
        let keys_sealed = self.require_app_password()?.keys_sealed();
        let entry = self
            .app
            .unlock_app_password(password, now_ms())
            .await
            .map_err(map_app_password_error)?;
        if entry == AppPasswordEntry::Duress {
            return Ok(AppUnlock::Duress);
        }
        // With a network already running, the mailbox pass an unlock makes
        // possible runs now, on the root the unlock opened. The first unlock
        // leaves the root for the network start that follows it; an unlock
        // with no network to start either releases the root now.
        let resumed = self.network.lock().await.resume_mailbox_setup().await;
        if resumed || !keys_sealed {
            self.app.release_unlock_root();
        }
        self.app_lock.set_locked(false);
        self.unlocked_presence();
        self.deadhand_moved();
        Ok(AppUnlock::Unlocked {
            status: self.app_lock_status()?,
            keys_opened: keys_sealed,
        })
    }

    /// Seals the device keys with `new_password`, or changes the password
    /// from `current_password`. The app stays unlocked, unless it was locked
    /// while the change ran: that lock stays.
    pub async fn app_password_set(
        &self,
        current_password: Option<String>,
        new_password: String,
    ) -> Result<AppLockStatusResponse, DesktopStateError> {
        self.app_password_set_gated(current_password, new_password, std::future::ready(()))
            .await
    }

    /// [`Self::app_password_set`]; `committed` is awaited once the new
    /// sealing is in place and before the lock is settled (tests hold the
    /// change there).
    async fn app_password_set_gated(
        &self,
        current_password: Option<String>,
        new_password: String,
        committed: impl std::future::Future<Output = ()>,
    ) -> Result<AppLockStatusResponse, DesktopStateError> {
        let current_password = current_password.map(app_password_input).transpose()?;
        let new_password = app_password_input(new_password)?;
        // Taken before the check: any lock from here on outlives this change.
        let locks = self.app_lock.locks();
        self.require_app_unlocked()?;
        self.app
            .set_app_password(current_password, new_password, now_ms())
            .await
            .map_err(map_app_password_error)?;
        committed.await;
        self.app_lock.settle_password_change(locks);
        self.deadhand_moved();
        self.app_lock_status()
    }

    /// Seals the device keys back to the OS keystore once `current_password`
    /// is checked: the app then works as it does without a password, and
    /// every deadhand trigger is off.
    pub async fn app_password_remove(
        &self,
        current_password: String,
    ) -> Result<AppLockStatusResponse, DesktopStateError> {
        let current_password = app_password_input(current_password)?;
        self.require_app_unlocked()?;
        self.app
            .remove_app_password(current_password, now_ms())
            .await
            .map_err(map_app_password_error)?;
        // #173 rule 5: a device that loses its only gate must not strand its locked chats. With
        // no platform prompt left, removing the password unlocks every chat.
        if !crate::presence::available().await {
            self.chat_lock.unlock_all(&self.app);
        }
        self.app_lock.set_locked(false);
        self.unlocked_presence();
        self.deadhand_moved();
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
        self.deadhand_wake();
    }

    /// Whether the app is locked now: the startup prompt or the lock screen;
    /// `None` without an app password.
    pub(super) fn app_locked(&self) -> Option<bool> {
        let status = self.app.app_password_status().ok()?;
        status
            .password_set()
            .then(|| status.keys_sealed() || self.app_lock.locked())
    }

    /// The native UI gate at Android display time. The worker has already
    /// checked sealed keys. Do not load vault records on the UI thread.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn notice_ui_locked(&self) -> bool {
        self.app_lock.locked()
    }

    /// Whether the app lock is on now (an AI agent's local bot reaches none of this account's
    /// DMs while it is, `local_mcp.rs`).
    pub(crate) fn ui_locked(&self) -> bool {
        self.app_locked() == Some(true)
    }

    /// Locks the UI for a wipe: nothing stays on screen behind it.
    pub(super) fn lock_for_wipe(&self) {
        self.app_lock.set_locked(true);
        self.stop_voice_test();
        self.deadhand_wake();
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

    /// Whether the UI is locked now, without a store read: the command
    /// boundary asks this for every guarded command (`app_lock_guard.rs`).
    pub(crate) fn app_ui_locked(&self) -> bool {
        self.app_lock.locked()
    }

    pub(crate) fn require_app_unlocked(&self) -> Result<(), DesktopStateError> {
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
    app_password_input_zeroizing(Zeroizing::new(value))
}

/// The same check for a password already held in a zeroizing string.
pub(super) fn app_password_input_zeroizing(
    mut value: Zeroizing<String>,
) -> Result<VaultPassword, DesktopStateError> {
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

/// The phone's Lock settings beyond the password (`hub_app::lock_settings`) and the biometric
/// unlock (`hub_app::biometric_unlock`). Every change takes the app password.
impl DesktopState {
    pub(crate) fn biometric_offer(&self) -> Result<hub_app::BiometricOffer, DesktopStateError> {
        self.app
            .biometric_unlock_offer()
            .map_err(map_app_password_error)
    }

    #[must_use]
    pub(crate) fn lock_calls_require_unlock(&self) -> bool {
        self.app.lock_calls_require_unlock()
    }

    pub(crate) async fn set_lock_calls_require_unlock(
        &self,
        enabled: bool,
        password: String,
    ) -> Result<(), DesktopStateError> {
        let password = app_password_input(password)?;
        self.app
            .set_lock_calls_require_unlock(enabled, password, now_ms())
            .await
            .map_err(map_app_password_error)
    }

    /// Turning the biometric unlock on, step one: the data key and what its wrap binds to.
    pub(crate) async fn begin_biometric_unlock(
        &self,
        password: String,
    ) -> Result<(Zeroizing<[u8; 32]>, [u8; 32]), DesktopStateError> {
        let password = app_password_input(password)?;
        self.app
            .begin_biometric_unlock(password, now_ms())
            .await
            .map_err(map_app_password_error)
    }

    pub(crate) fn finish_biometric_unlock(
        &self,
        wrap: hub_app::BiometricWrap,
    ) -> Result<(), DesktopStateError> {
        self.app
            .finish_biometric_unlock(wrap)
            .map_err(map_app_password_error)
    }

    pub(crate) async fn disable_biometric_unlock(
        &self,
        password: String,
    ) -> Result<(), DesktopStateError> {
        let password = app_password_input(password)?;
        self.app
            .disable_biometric_unlock_with_password(password, now_ms())
            .await
            .map_err(map_app_password_error)
    }

    /// The wrap a biometric unlock opens, while the unlock is offered.
    pub(crate) fn biometric_material(
        &self,
    ) -> Result<Option<hub_app::BiometricMaterial>, DesktopStateError> {
        self.app
            .biometric_unlock_material()
            .map_err(map_app_password_error)
    }

    pub(crate) fn record_biometric_failures(&self, failures: u8) {
        self.app.record_biometric_failures(failures);
    }

    /// The fingerprint changed: the wrap opens nothing any more.
    pub(crate) fn forget_biometric_unlock(&self) {
        self.app.disable_biometric_unlock();
    }

    /// Unlocks with the data key a biometric check released, as [`Self::app_unlock`] does with
    /// the password (there is no duress path: no password was entered).
    pub(crate) async fn app_unlock_biometric(
        &self,
        dek: Zeroizing<[u8; 32]>,
    ) -> Result<AppUnlock, DesktopStateError> {
        let keys_sealed = self.require_app_password()?.keys_sealed();
        self.app
            .unlock_app_with_biometric(dek, now_ms())
            .await
            .map_err(map_app_password_error)?;
        self.app_lock.set_locked(false);
        self.unlocked_presence();
        self.deadhand_moved();
        Ok(AppUnlock::Unlocked {
            status: self.app_lock_status()?,
            keys_opened: keys_sealed,
        })
    }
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
        AppPasswordError::SameAsDuress => AppLockErrorKind::SameAsDuress,
        AppPasswordError::RestorePending => AppLockErrorKind::RestorePending,
        AppPasswordError::ActivityNotSaved => AppLockErrorKind::ActivityNotSaved,
        AppPasswordError::Vault(hub_crypto::VaultError::InvalidPayload) => {
            AppLockErrorKind::UnreadablePayload
        }
        AppPasswordError::WorkerStopped
        | AppPasswordError::TriggersOff(_)
        | AppPasswordError::Unlock(_)
        | AppPasswordError::Vault(_)
        | AppPasswordError::Store(_) => AppLockErrorKind::Failed,
    })
}

#[cfg(test)]
mod tests;
