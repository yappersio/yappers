//! The app password (test round 1, T30), as Telegram Desktop's local
//! passcode works. It is optional: without one this device's key vault stays
//! sealed by the OS keystore and nothing here runs. With one:
//!
//! - the device vault is re-sealed with it (Argon2id at hub-crypto's current
//!   parameters) instead of the OS keystore;
//! - a new process starts with the device keys sealed: every device unlock
//!   (`unlock_local_device_platform_user` and the others) is refused as
//!   `AppPasswordLocked`, so nothing can sign or connect;
//! - one correct entry opens the vault in memory for the rest of the
//!   process: every device unlock then hands out a copy of the open vault. A
//!   lock of the app is the UI's and never closes it, so the network, sync,
//!   calls and transfers keep running behind a lock screen.
//!
//! Both vaults are re-sealed. The device vault keeps the root-derived
//! recovery material (capability, topic, restore rendezvous secrets), so the
//! account runtime reads it at every start without opening the root. When the
//! device holds the account root, the same app password seals the root too:
//! every root operation asks for it, and the OS keystore entry opens neither
//! vault.
//!
//! Every re-seal is one atomic swap of each vault file
//! (`VaultRepository::replace_exact`): the old sealing stays whole until the
//! new one is durable. When both files change, a small journal beside them
//! records the exact old and new records before the first swap; a crash
//! between the files leaves the next start able to finish the swap without
//! either password. A keystore credential the new sealing needs is written
//! before the swap; one the old sealing held is deleted after it (a crash in
//! between leaves an orphaned credential that opens nothing on disk). Wrong
//! passwords back off exponentially through the vault's own unlock throttle,
//! which lives in the vault file and so survives a restart. Vaults are per
//! device: two devices of one account keep their own passwords, or none.
//!
//! Every password entry derives the deadhand's duress verifier too, when one
//! is set (test round 1, T44; see `deadhand.rs`), in the same blocking task
//! and under the same backoff: an unlock that meets the duress password
//! answers [`AppPasswordEntry::Duress`] and opens nothing, and the caller
//! wipes. A change or removal of the password treats it as a wrong one.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::ids::AccountId;
use hub_crypto::{
    DeviceVaultSession, OsEntropy, RootVaultSession, UnlockThrottle, VaultError, VaultPassword,
    VaultProtectorKind, VaultRecord, VaultRecordKind,
};
use hub_store::{LocalIdentity, Store, StoreError, VaultAccessError, VaultKey, VaultSnapshot};
use serde::{Deserialize, Serialize};

use crate::{HubApp, LocalDeviceUnlockError, UnlockedLocalDevice, deadhand, local_device};

/// Whether this device has an app password, and what it allows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppPasswordStatus {
    password_set: bool,
    keys_sealed: bool,
    retry_not_before_ms: u64,
}

impl AppPasswordStatus {
    /// The device vault is sealed with an app password.
    #[must_use]
    pub const fn password_set(self) -> bool {
        self.password_set
    }

    /// The password is set and was not entered in this process yet: the
    /// device can neither sign nor connect.
    #[must_use]
    pub const fn keys_sealed(self) -> bool {
        self.keys_sealed
    }

    /// Before this Unix millisecond a password entry is refused as backed
    /// off; `0` when there is no backoff.
    #[must_use]
    pub const fn retry_not_before_ms(self) -> u64 {
        self.retry_not_before_ms
    }
}

/// What a correct password entry at an unlock was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppPasswordEntry {
    /// The app password: the device vault is open.
    Unlocked,
    /// The deadhand's duress password: nothing was opened, and the caller
    /// wipes this device (see `deadhand.rs`).
    Duress,
}

/// The root one or more actions hold open, and how many still need it.
pub(crate) struct OpenRoot {
    root: RootVaultSession,
    holders: usize,
}

/// The device vault the app password opened, and the one-at-a-time gate of
/// every password and deadhand operation.
#[derive(Default)]
pub(crate) struct AppPasswordState {
    open: Mutex<Option<UnlockedLocalDevice>>,
    open_root: Mutex<Option<OpenRoot>>,
    pub(crate) operations: tokio::sync::Mutex<()>,
    /// Serializes deadhand settings/activity writes and holds the latest authenticated
    /// activity until its independent durable record commits, including after relock.
    pub(crate) deadhand_pending_activity: Mutex<Option<u64>>,
}

/// A correct entry: the app password's open vault, or the duress password.
// Keep unlocked device material inline rather than introducing another heap-owned secret carrier.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PasswordCheck {
    App { device: UnlockedLocalDevice },
    Duress { retry_at_ms: u64 },
}

#[derive(Debug, thiserror::Error)]
pub enum AppPasswordError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("no app password is set")]
    NotSet,
    #[error("the current app password is required")]
    CurrentRequired,
    #[error("the app password is wrong; the next entry waits until {retry_at_ms}")]
    Wrong { retry_at_ms: u64 },
    #[error("app password entries are backed off until {retry_at_ms}")]
    Throttled { retry_at_ms: u64 },
    #[error("the operating-system keystore is unavailable")]
    KeystoreUnavailable,
    #[error("the operating-system keystore refused the device vault")]
    KeystoreFailed,
    #[error("the device vault changed while it was being re-sealed")]
    Conflict,
    #[error("the app password must differ from the duress password")]
    SameAsDuress,
    /// A restore of this account is not finished: its journal still holds
    /// the sealed keys it was staged with, and a re-seal waits until it is.
    #[error("an account restore is still finishing")]
    RestorePending,
    #[error("the deadhand triggers could not be turned off")]
    TriggersOff(#[source] std::io::Error),
    /// Authenticated unlock activity could not be saved durably; the unlock is refused.
    #[error("the inactivity timer activity could not be saved")]
    ActivityNotSaved,
    #[error("the app password worker stopped")]
    WorkerStopped,
    #[error(transparent)]
    Unlock(#[from] LocalDeviceUnlockError),
    #[error(transparent)]
    Vault(VaultError),
    #[error(transparent)]
    Store(StoreError),
}

/// Where a re-seal can be cut short: after the new sealing exists (and any
/// keystore credential it needs is written) but before the swap, between the
/// device and root swaps, and after both swaps but before the old sealing's
/// cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResealStage {
    Sealed,
    BetweenFiles,
    Replaced,
}

impl HubApp {
    pub fn app_password_status(&self) -> Result<AppPasswordStatus, AppPasswordError> {
        let now_ms = hub_core::time::unix_now_ms_saturating();
        if let Some(pending) = self
            .store()
            .pending_restore_material()
            .map_err(AppPasswordError::Store)?
        {
            let device = self
                .store()
                .vault()
                .load(VaultKey::new(
                    pending.status().account_id,
                    VaultRecordKind::Device,
                ))
                .map_err(AppPasswordError::Store)?;
            let root = self
                .store()
                .vault()
                .load(VaultKey::new(
                    pending.status().account_id,
                    VaultRecordKind::Root,
                ))
                .map_err(AppPasswordError::Store)?;
            let password_set = device.protector_kind() == VaultProtectorKind::PasswordArgon2id
                || root.protector_kind() == VaultProtectorKind::PasswordArgon2id;
            return Ok(AppPasswordStatus {
                password_set,
                keys_sealed: password_set && !self.restore_password_is_open(pending.nonce()),
                retry_not_before_ms: device
                    .throttle()
                    .retry_not_before_ms(now_ms)
                    .max(root.throttle().retry_not_before_ms(now_ms)),
            });
        }
        let identity = self.app_password_identity()?;
        let sealed = self
            .store()
            .vault()
            .load(device_key(identity))
            .map_err(AppPasswordError::Store)?;
        let password_set = sealed.protector_kind() == VaultProtectorKind::PasswordArgon2id;
        Ok(AppPasswordStatus {
            password_set,
            keys_sealed: password_set && !self.app_password_is_open(),
            retry_not_before_ms: if password_set {
                sealed.throttle().retry_not_before_ms(now_ms)
            } else {
                0
            },
        })
    }

    /// Checks `password` against the sealed device vault and opens the vault
    /// for the rest of the process (it stays open when it was). Nothing is
    /// re-sealed. A wrong entry backs the next one off. The duress password
    /// opens nothing and answers [`AppPasswordEntry::Duress`].
    ///
    /// A correct entry also opens a password-sealed root for this unlock: it
    /// signs the restore rendezvous grants due now and stays held for the
    /// mailbox resume the person's unlock makes possible. The desktop releases
    /// it when that pass finishes ([`Self::release_unlock_root`]).
    pub async fn unlock_app_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<AppPasswordEntry, AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        if self
            .store()
            .pending_restore_material()
            .map_err(AppPasswordError::Store)?
            .is_some()
        {
            self.unlock_restore_password(password, now_ms).await?;
            return Ok(AppPasswordEntry::Unlocked);
        }
        let identity = self.app_password_identity()?;
        let root_password = password.clone();
        match self.check_app_password(identity, password, now_ms).await? {
            PasswordCheck::App { device } => {
                self.record_deadhand_unlock(now_ms)?;
                self.replace_app_password_open(Some(device));
                self.hold_unlock_root(identity, &root_password, now_ms)
                    .await;
                self.biometric_password_entered();
                Ok(AppPasswordEntry::Unlocked)
            }
            PasswordCheck::Duress { .. } => Ok(AppPasswordEntry::Duress),
        }
    }

    /// Opens the password-sealed root for this unlock, signs the restore
    /// grants due now, and keeps one holder for the mailbox resume. Best
    /// effort: a root sealed under another password (a lost journal) keeps
    /// the device unlock valid without it.
    async fn hold_unlock_root(
        &self,
        identity: LocalIdentity,
        password: &VaultPassword,
        now_ms: u64,
    ) {
        let account = identity.account_id();
        let root = match self.app_password_open_root(account) {
            Ok(Some(root)) => root,
            _ => {
                let key = VaultKey::new(account, VaultRecordKind::Root);
                let Ok(sealed) = self.store().vault().load(key) else {
                    return;
                };
                if sealed.protector_kind() != VaultProtectorKind::PasswordArgon2id {
                    return;
                }
                let Ok(root) = self
                    .unlock_root_password_blocking(key, password, now_ms)
                    .await
                else {
                    return;
                };
                root
            }
        };
        self.issue_restore_rendezvous_grants(&root, now_ms).await;
        if let Some(previous) = self.hold_app_password_root(root) {
            previous.lock();
        }
        self.unlock_root_held
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Confirms `password` before a root operation on an account whose app
    /// password seals only the device vault (the root stays with the OS
    /// keystore). Only the app password counts: the duress password is a
    /// wrong one here, and a wrong entry backs the next one off. Nothing is
    /// opened for later or re-sealed.
    pub async fn confirm_app_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        let identity = self.app_password_identity()?;
        self.unlock_with_app_password(identity, password, now_ms)
            .await?
            .lock();
        Ok(())
    }

    /// Seals both vaults with `new`: from the OS keystore when no password is
    /// set (`current` must then be `None`), or from the current password,
    /// which `current` must name. The device vault stays open.
    pub async fn set_app_password(
        &self,
        current: Option<VaultPassword>,
        new: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        let identity = self.app_password_identity()?;
        self.require_no_pending_restore()?;
        let key = device_key(identity);
        let vault_store = self.store().vault();
        let sealed = vault_store.load(key).map_err(AppPasswordError::Store)?;
        let unlocked = match (sealed.protector_kind(), current.clone()) {
            (VaultProtectorKind::PasswordArgon2id, Some(current)) => {
                self.unlock_with_app_password(identity, current, now_ms)
                    .await?
            }
            (VaultProtectorKind::PasswordArgon2id, None) => {
                return Err(AppPasswordError::CurrentRequired);
            }
            (_, Some(_)) => return Err(AppPasswordError::NotSet),
            (_, None) => {
                let vault = vault_store
                    .unlock_exact_device_platform_user(key, sealed.record())
                    .await
                    .map_err(keystore_access_error)?
                    .ok_or(AppPasswordError::Conflict)?;
                local_device::validate_unlocked(identity, vault)?
            }
        };
        let account_id = identity.account_id();
        let root_key = VaultKey::new(account_id, VaultRecordKind::Root);
        let root_sealed = match vault_store.load(root_key) {
            Ok(snapshot) => Some(snapshot),
            Err(StoreError::VaultNotFound) => None,
            Err(error) => return Err(AppPasswordError::Store(error)),
        };
        let root = match &root_sealed {
            Some(root_sealed) => Some(match self.app_password_open_root(account_id)? {
                Some(root) => root,
                None if root_sealed.protector_kind() == VaultProtectorKind::PasswordArgon2id => {
                    let current = current.ok_or(AppPasswordError::CurrentRequired)?;
                    self.unlock_root_password_blocking(root_key, &current, now_ms)
                        .await
                        .map_err(|error| self.password_unlock_error(root_key, error, now_ms))?
                }
                None => vault_store
                    .unlock_root_platform_user(root_key)
                    .await
                    .map_err(vault_access_error)?,
            }),
            None => None,
        };
        let grant_root = root.as_ref().and_then(|root| root.duplicate().ok());
        let data_dir = self.store().data_dir().to_path_buf();
        let (unlocked, device_record, root_record) = blocking(move || {
            // The duress password would otherwise open the vault instead of
            // wiping it.
            if deadhand::duress_matches(&data_dir, &new) {
                return (unlocked, Err(AppPasswordError::SameAsDuress), None);
            }
            let device = unlocked
                .vault()
                .duplicate()
                .and_then(|vault| vault.seal_password(account_id, &new, &mut OsEntropy));
            let root = root.map(|root| root.seal_password(&new, &mut OsEntropy));
            (unlocked, device.map_err(AppPasswordError::Vault), root)
        })
        .await?;
        let device_record = device_record?;
        let root_record = root_record.transpose().map_err(AppPasswordError::Vault)?;
        reseal_fault(account_id, ResealStage::Sealed)?;
        // Refuse an unsaved renewal before changing which password opens the vault.
        self.record_deadhand_unlock(now_ms)?;
        // The open vault goes in before the swap: a device unlock racing it
        // gets the open copy rather than a refusal from the new sealing.
        let previous = self.replace_app_password_open(Some(unlocked));
        let outcome = match swap_both_vaults(
            self.store(),
            account_id,
            &sealed,
            &device_record,
            root_sealed.as_ref(),
            root_record.as_ref(),
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                // A swap that failed after its rename left the new sealing in
                // place, which the open vault then belongs to. The old sealing's
                // cleanup waits for a swap known to be durable.
                if !vault_store.contains_exact(&device_record).unwrap_or(true) {
                    self.replace_app_password_open(previous);
                }
                return Err(error);
            }
        };
        // A journal that still names the old records owns their credentials:
        // the next start discards them before it removes the journal.
        if outcome == SwapOutcome::Complete {
            if matches!(
                sealed.protector_kind(),
                VaultProtectorKind::LinuxSecretService
                    | VaultProtectorKind::MacOsUserKeychain
                    | VaultProtectorKind::AndroidKeystore
            ) {
                // The old keystore credential opens nothing on disk any more; a
                // failed deletion only leaves it orphaned.
                let _ = sealed
                    .record()
                    .discard_device_platform_user_credential(
                        account_id,
                        identity.device_id(),
                        identity.device_generation(),
                    )
                    .await;
            }
            if let Some(root_sealed) = &root_sealed {
                let _ = root_sealed.record().discard_platform_credential().await;
            }
        }
        if let Some(root) = grant_root {
            self.issue_restore_rendezvous_grants(&root, now_ms).await;
            root.lock();
        }
        // A new sealing: a biometric wrap of the old data key opens nothing any more.
        self.disable_biometric_unlock();
        Ok(())
    }

    /// Seals both vaults back to the OS keystore once `current` is checked.
    /// The app then works as it does without a password, so every deadhand
    /// trigger is turned off first.
    pub async fn remove_app_password(
        &self,
        current: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        let identity = self.app_password_identity()?;
        self.require_no_pending_restore()?;
        let vault_store = self.store().vault();
        let sealed = vault_store
            .load(device_key(identity))
            .map_err(AppPasswordError::Store)?;
        if sealed.protector_kind() != VaultProtectorKind::PasswordArgon2id {
            return Err(AppPasswordError::NotSet);
        }
        let unlocked = self
            .unlock_with_app_password(identity, current.clone(), now_ms)
            .await?;
        self.remove_deadhand_settings()
            .map_err(AppPasswordError::TriggersOff)?;
        let account_id = identity.account_id();
        let root_key = VaultKey::new(account_id, VaultRecordKind::Root);
        let root_sealed = match vault_store.load(root_key) {
            Ok(snapshot) => Some(snapshot),
            Err(StoreError::VaultNotFound) => None,
            Err(error) => return Err(AppPasswordError::Store(error)),
        };
        let root = match &root_sealed {
            Some(root_sealed) => Some(match self.app_password_open_root(account_id)? {
                Some(root) => root,
                None if root_sealed.protector_kind() == VaultProtectorKind::PasswordArgon2id => {
                    self.unlock_root_password_blocking(root_key, &current, now_ms)
                        .await
                        .map_err(|error| self.password_unlock_error(root_key, error, now_ms))?
                }
                None => vault_store
                    .unlock_root_platform_user(root_key)
                    .await
                    .map_err(vault_access_error)?,
            }),
            None => None,
        };
        let device_prepared = unlocked
            .vault()
            .prepare_platform_user_async(account_id, &mut OsEntropy)
            .await
            .map_err(keystore_error)?;
        let root_prepared = match &root {
            Some(root) => Some(
                root.prepare_platform_user_async(&mut OsEntropy)
                    .await
                    .map_err(keystore_error)?,
            ),
            None => None,
        };
        // The new sealing's keystore credential is written before the swap:
        // until the swap is durable the password sealing stays in place.
        let device_pending = device_prepared.publish().await.map_err(keystore_error)?;
        let root_pending = match root_prepared {
            Some(prepared) => match prepared.publish().await {
                Ok(pending) => Some(pending),
                Err(error) => {
                    let _ = device_pending.discard().await;
                    return Err(keystore_error(error));
                }
            },
            None => None,
        };
        if let Err(error) = reseal_fault(account_id, ResealStage::Sealed) {
            let _ = device_pending.discard().await;
            if let Some(pending) = root_pending {
                let _ = pending.discard().await;
            }
            return Err(error);
        }
        let device_replacement = device_pending.record().clone();
        let root_replacement = root_pending
            .as_ref()
            .map(|pending| pending.record().clone());
        if let Err(error) = swap_both_vaults(
            self.store(),
            account_id,
            &sealed,
            &device_replacement,
            root_sealed.as_ref(),
            root_replacement.as_ref(),
        ) {
            // A failed device swap removed the journal: no journal names these
            // records, so the unused keystore credentials can go. A crash
            // injected after the device swap landed keeps them for the next
            // start, which finishes the root record.
            let retained = vault_store
                .contains_exact(&device_replacement)
                .unwrap_or(true);
            if retained {
                let _record = device_pending.commit();
                if let Some(pending) = root_pending {
                    let _record = pending.commit();
                }
            } else {
                let _ = device_pending.discard().await;
                if let Some(pending) = root_pending {
                    let _ = pending.discard().await;
                }
            }
            return Err(error);
        }
        let _record = device_pending.commit();
        if let Some(pending) = root_pending {
            let _record = pending.commit();
        }
        if let Some(root) = &root {
            self.issue_restore_rendezvous_grants(root, now_ms).await;
        }
        self.disable_biometric_unlock();
        if let Some(previous) = self.replace_app_password_open(None) {
            previous.lock();
        }
        if let Some(previous) = self.replace_app_password_open_root(None) {
            previous.lock();
        }
        unlocked.lock();
        if let Some(root) = root {
            root.lock();
        }
        Ok(())
    }

    /// A copy of the vault the app password opened, for a device unlock;
    /// `None` when none is open (no password, or not entered yet).
    pub(crate) fn app_password_open_device(
        &self,
        identity: LocalIdentity,
    ) -> Result<Option<UnlockedLocalDevice>, LocalDeviceUnlockError> {
        let open = self
            .app_password
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(open) = open.as_ref() else {
            return Ok(None);
        };
        if open.identity() != identity {
            return Err(LocalDeviceUnlockError::DeviceIdentityMismatch);
        }
        open.duplicate()
            .map(Some)
            .map_err(|error| LocalDeviceUnlockError::Vault(VaultAccessError::Vault(error)))
    }

    /// Whether the app password is holding `account_id`'s root open for an
    /// action or the unlock's mailbox resume.
    #[must_use]
    pub fn app_password_root_is_open(&self, account_id: AccountId) -> bool {
        self.app_password
            .open_root
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|open| open.root.root().account_id() == account_id)
    }

    /// Test-only: the open root reads as opened `by` earlier, as if its password had been
    /// typed then.
    #[cfg(test)]
    pub(crate) fn backdate_open_root_for_test(&self, by: std::time::Duration) {
        if let Some(open) = self
            .app_password
            .open_root
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            open.root.backdate_unlock_for_test(by);
        }
    }

    pub(crate) fn app_password_open_root(
        &self,
        account_id: AccountId,
    ) -> Result<Option<RootVaultSession>, AppPasswordError> {
        let open = self
            .app_password
            .open_root
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(open) = open.as_ref() else {
            return Ok(None);
        };
        if open.root.root().account_id() != account_id {
            return Err(AppPasswordError::AccountNotInitialized);
        }
        // H-A: the action's session limit counts from this handout, not from the password
        // entry that opened the root, which may lie minutes before (a pairing comparison).
        open.root
            .duplicate_for_action()
            .map(Some)
            .map_err(AppPasswordError::Vault)
    }

    /// Opens the device vault an account was just created or imported with
    /// under `password` (see `account_initialization.rs`), as a password
    /// entry would: the new account starts unlocked.
    pub(crate) fn open_initial_app_password_vault(
        &self,
        identity: LocalIdentity,
        record: &VaultRecord,
        password: &VaultPassword,
    ) -> Result<(), AppPasswordError> {
        let vault = record
            .unlock_device_password(password, &mut UnlockThrottle::default(), 0)
            .map_err(AppPasswordError::Vault)?;
        let unlocked = local_device::validate_unlocked(identity, vault)?;
        self.replace_app_password_open(Some(unlocked));
        let root_key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let root_record = self
            .store()
            .vault()
            .load(root_key)
            .map_err(AppPasswordError::Store)?;
        if root_record.protector_kind() == VaultProtectorKind::PasswordArgon2id {
            let root = self
                .store()
                .vault()
                .unlock_root_password(root_key, password, 0)
                .map_err(vault_access_error)?;
            if let Some(previous) = self.replace_app_password_open_root(Some(root)) {
                previous.lock();
            }
        }
        Ok(())
    }

    /// A restore's journal keeps the exact sealed vault records it was
    /// staged with until it is Ready; a re-seal before then would leave the
    /// journal naming a sealing the vault no longer holds.
    fn require_no_pending_restore(&self) -> Result<(), AppPasswordError> {
        if self
            .store()
            .pending_restore_material()
            .map_err(AppPasswordError::Store)?
            .is_some()
        {
            return Err(AppPasswordError::RestorePending);
        }
        Ok(())
    }

    pub(crate) fn app_password_identity(&self) -> Result<LocalIdentity, AppPasswordError> {
        self.store()
            .local_identity()
            .map_err(AppPasswordError::Store)?
            .ok_or(AppPasswordError::AccountNotInitialized)
    }

    fn app_password_is_open(&self) -> bool {
        self.app_password
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub(crate) fn replace_app_password_open(
        &self,
        next: Option<UnlockedLocalDevice>,
    ) -> Option<UnlockedLocalDevice> {
        let mut open = self
            .app_password
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *open, next)
    }

    pub(crate) fn replace_app_password_open_root(
        &self,
        next: Option<RootVaultSession>,
    ) -> Option<RootVaultSession> {
        let mut open = self
            .app_password
            .open_root
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A root stored here is an open cache, not an action's hold: only
        // `hold_app_password_root` and `open_local_root_with_password` add one.
        let previous =
            std::mem::replace(&mut *open, next.map(|root| OpenRoot { root, holders: 0 }));
        previous.map(|open| open.root)
    }

    /// Adds one holder to the open root, or sets it when none is open. A
    /// different account's root replaces the slot and is returned to lock.
    pub(crate) fn hold_app_password_root(
        &self,
        root: RootVaultSession,
    ) -> Option<RootVaultSession> {
        let mut open = self
            .app_password
            .open_root
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = open.as_mut()
            && current.root.root().account_id() == root.root().account_id()
        {
            current.holders = current.holders.saturating_add(1);
            return None;
        }
        open.replace(OpenRoot { root, holders: 1 })
            .map(|open| open.root)
    }

    /// Releases one action's hold on the open root. The root closes when its
    /// last holder releases it, so a restore or approval ending keeps the
    /// root a shown pairing code still holds.
    pub fn close_root_action(&self) {
        let closing = {
            let mut open = self
                .app_password
                .open_root
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(current) = open.as_mut() else {
                return;
            };
            if current.holders > 1 {
                current.holders -= 1;
                return;
            }
            open.take()
        };
        if let Some(open) = closing {
            open.root.lock();
        }
    }

    /// Releases the root an app-password unlock opened for its grants and
    /// mailbox resume; the desktop calls it when that pass finishes.
    pub fn release_unlock_root(&self) {
        if self
            .unlock_root_held
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.close_root_action();
        }
    }

    /// Drops the password-opened recovery root while the UI is locked.
    pub fn close_app_password_root(&self) {
        self.unlock_root_held
            .store(false, std::sync::atomic::Ordering::Release);
        if let Some(root) = self.replace_app_password_open_root(None) {
            root.lock();
        }
    }

    /// Checks `password` where only the app password counts: the duress
    /// password is a wrong one here.
    pub(crate) async fn unlock_with_app_password(
        &self,
        identity: LocalIdentity,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<UnlockedLocalDevice, AppPasswordError> {
        match self.check_app_password(identity, password, now_ms).await? {
            PasswordCheck::App { device } => Ok(device),
            PasswordCheck::Duress { retry_at_ms } => Err(AppPasswordError::Wrong { retry_at_ms }),
        }
    }

    /// Unlocks the password-sealed device vault off the async runtime (the
    /// key derivation takes a noticeable fraction of a second), recording the
    /// attempt in the vault's durable throttle. The same blocking task then
    /// derives the duress verifier, when one is set, whatever the vault
    /// answered (unless the entry was backed off), so an entry of either
    /// password, or of a wrong one, costs the same.
    pub(crate) async fn check_app_password(
        &self,
        identity: LocalIdentity,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<PasswordCheck, AppPasswordError> {
        let key = device_key(identity);
        let store = Arc::clone(&self.store);
        let check = move || {
            let vault = unlock_sealed_device(&store, key, &password, now_ms);
            let throttled = matches!(
                vault,
                Err(VaultAccessError::Vault(VaultError::UnlockThrottled { .. }))
            );
            let duress = !throttled && deadhand::duress_matches(store.data_dir(), &password);
            (vault, duress)
        };
        match blocking(check).await? {
            (Ok(vault), _) => local_device::validate_unlocked(identity, vault)
                .map(|device| PasswordCheck::App { device })
                .map_err(Into::into),
            (Err(VaultAccessError::Vault(VaultError::UnlockFailed)), true) => {
                Ok(PasswordCheck::Duress {
                    retry_at_ms: self.password_retry_at_ms(key, now_ms),
                })
            }
            (Err(error), _) => Err(self.password_unlock_error(key, error, now_ms)),
        }
    }

    fn password_retry_at_ms(&self, key: VaultKey, now_ms: u64) -> u64 {
        self.store()
            .vault()
            .load(key)
            .map_or(0, |sealed| sealed.throttle().retry_not_before_ms(now_ms))
    }

    pub(crate) fn password_unlock_error(
        &self,
        key: VaultKey,
        error: VaultAccessError,
        now_ms: u64,
    ) -> AppPasswordError {
        match error {
            VaultAccessError::Vault(VaultError::UnlockFailed) => AppPasswordError::Wrong {
                retry_at_ms: self.password_retry_at_ms(key, now_ms),
            },
            VaultAccessError::Vault(VaultError::UnlockThrottled { retry_at_ms }) => {
                AppPasswordError::Throttled { retry_at_ms }
            }
            VaultAccessError::Vault(VaultError::ProtectorMismatch) => AppPasswordError::NotSet,
            VaultAccessError::Vault(error) => AppPasswordError::Vault(error),
            VaultAccessError::Store(error) => AppPasswordError::Store(error),
        }
    }
}

fn vault_access_error(error: VaultAccessError) -> AppPasswordError {
    match error {
        VaultAccessError::Vault(error) => AppPasswordError::Vault(error),
        VaultAccessError::Store(error) => AppPasswordError::Store(error),
    }
}

fn device_key(identity: LocalIdentity) -> VaultKey {
    VaultKey::new(identity.account_id(), VaultRecordKind::Device)
}

const SWAP_JOURNAL_VERSION: u16 = 1;
pub(crate) const SWAP_JOURNAL_FILE: &str = "vault-reseal.journal";
pub(crate) const SWAP_JOURNAL_TEMP: &str = "vault-reseal.journal.tmp";
const MAX_SWAP_JOURNAL_BYTES: usize = 96 * 1024;

/// The exact old and new records of a two-file re-seal. It holds only sealed
/// records, never a password or a key.
#[derive(Serialize, Deserialize)]
struct VaultSwapJournal {
    version: u16,
    account_id: AccountId,
    device_old: Vec<u8>,
    device_new: Vec<u8>,
    root_old: Option<Vec<u8>>,
    root_new: Option<Vec<u8>>,
}

impl VaultSwapJournal {
    fn new(
        account_id: AccountId,
        device_old: &VaultRecord,
        device_new: &VaultRecord,
        root_old: Option<&VaultRecord>,
        root_new: Option<&VaultRecord>,
    ) -> Result<Self, AppPasswordError> {
        Ok(Self {
            version: SWAP_JOURNAL_VERSION,
            account_id,
            device_old: device_old.encode().map_err(AppPasswordError::Vault)?,
            device_new: device_new.encode().map_err(AppPasswordError::Vault)?,
            root_old: root_old
                .map(|record| record.encode().map_err(AppPasswordError::Vault))
                .transpose()?,
            root_new: root_new
                .map(|record| record.encode().map_err(AppPasswordError::Vault))
                .transpose()?,
        })
    }
}

fn swap_journal_path(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join(name)
}

fn write_swap_journal(store: &Store, journal: &VaultSwapJournal) -> Result<(), AppPasswordError> {
    let encoded = postcard::to_allocvec(journal)
        .map_err(|_| AppPasswordError::Vault(VaultError::InvalidPayload))?;
    if encoded.len() > MAX_SWAP_JOURNAL_BYTES {
        return Err(AppPasswordError::Vault(VaultError::InvalidPayload));
    }
    let data_dir = store.data_dir();
    let path = swap_journal_path(data_dir, SWAP_JOURNAL_FILE);
    let temporary = swap_journal_path(data_dir, SWAP_JOURNAL_TEMP);
    match std::fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(AppPasswordError::Store(StoreError::VaultIo {
                operation: "clear an unfinished re-seal journal",
                path: temporary,
                source,
            }));
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|source| {
            AppPasswordError::Store(StoreError::VaultIo {
                operation: "create a re-seal journal",
                path: temporary.clone(),
                source,
            })
        })?;
    use std::io::Write;
    file.write_all(&encoded).map_err(|source| {
        AppPasswordError::Store(StoreError::VaultIo {
            operation: "write a re-seal journal",
            path: temporary.clone(),
            source,
        })
    })?;
    file.sync_all().map_err(|source| {
        AppPasswordError::Store(StoreError::VaultIo {
            operation: "sync a re-seal journal",
            path: temporary.clone(),
            source,
        })
    })?;
    drop(file);
    std::fs::rename(&temporary, &path).map_err(|source| {
        AppPasswordError::Store(StoreError::VaultIo {
            operation: "publish a re-seal journal",
            path,
            source,
        })
    })?;
    // The rename must be durable before the first vault file changes, or a
    // power loss could leave the device swapped with no journal to finish it.
    sync_swap_directory(data_dir)
}

fn read_swap_journal(data_dir: &Path) -> Result<Option<VaultSwapJournal>, AppPasswordError> {
    use std::io::Read;
    let path = swap_journal_path(data_dir, SWAP_JOURNAL_FILE);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(AppPasswordError::Store(StoreError::VaultIo {
                operation: "read a re-seal journal",
                path,
                source,
            }));
        }
    };
    let mut encoded = Vec::new();
    file.take(MAX_SWAP_JOURNAL_BYTES as u64 + 1)
        .read_to_end(&mut encoded)
        .map_err(|source| {
            AppPasswordError::Store(StoreError::VaultIo {
                operation: "read a re-seal journal",
                path: path.clone(),
                source,
            })
        })?;
    if encoded.len() > MAX_SWAP_JOURNAL_BYTES {
        return Err(AppPasswordError::Vault(VaultError::InvalidPayload));
    }
    let (journal, trailing) = postcard::take_from_bytes::<VaultSwapJournal>(&encoded)
        .map_err(|_| AppPasswordError::Vault(VaultError::InvalidPayload))?;
    if journal.version > SWAP_JOURNAL_VERSION {
        return Err(AppPasswordError::Vault(VaultError::NeedsNewerApp(
            "a vault re-seal journal",
        )));
    }
    if !trailing.is_empty() || journal.version != SWAP_JOURNAL_VERSION {
        return Err(AppPasswordError::Vault(VaultError::InvalidPayload));
    }
    Ok(Some(journal))
}

fn remove_swap_journal(store: &Store) -> Result<(), AppPasswordError> {
    remove_swap_journal_files(store.data_dir())
}

/// Removes the journal and any unfinished temporary beside it, then makes the
/// removal durable.
fn remove_swap_journal_files(data_dir: &Path) -> Result<(), AppPasswordError> {
    for name in [SWAP_JOURNAL_FILE, SWAP_JOURNAL_TEMP] {
        let path = swap_journal_path(data_dir, name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(AppPasswordError::Store(StoreError::VaultIo {
                    operation: "remove a re-seal journal",
                    path,
                    source,
                }));
            }
        }
    }
    sync_swap_directory(data_dir)
}

fn sync_swap_directory(data_dir: &Path) -> Result<(), AppPasswordError> {
    hub_store::sync_directory(data_dir).map_err(|source| {
        AppPasswordError::Store(StoreError::VaultIo {
            operation: "sync a re-seal journal directory",
            path: data_dir.to_path_buf(),
            source,
        })
    })
}

/// What a two-file swap left behind: `Complete` when neither a journal nor an
/// old credential still matters, `Pending` when the new device sealing is in
/// place and the journal will finish the root at the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwapOutcome {
    Complete,
    Pending,
}

/// Swaps the device record, then the root record when both exist, with the
/// journal written first so a crash between them is finished at the next
/// start (`finish_pending_vault_reseal`).
fn swap_both_vaults(
    store: &Store,
    account_id: AccountId,
    device_old: &VaultSnapshot,
    device_new: &VaultRecord,
    root_old: Option<&VaultSnapshot>,
    root_new: Option<&VaultRecord>,
) -> Result<SwapOutcome, AppPasswordError> {
    let journaled = match (root_old, root_new) {
        (Some(root_old), Some(root_new)) => {
            let journal = VaultSwapJournal::new(
                account_id,
                device_old.record(),
                device_new,
                Some(root_old.record()),
                Some(root_new),
            )?;
            write_swap_journal(store, &journal)?;
            true
        }
        (None, None) => false,
        _ => return Err(AppPasswordError::Conflict),
    };
    if let Err(error) = replace_vault_record(store, device_old, device_new) {
        if store.vault().contains_exact(device_new).unwrap_or(false) {
            // The new device sealing landed despite the error: a journaled
            // swap finishes the root at the next start; an unjournaled one is
            // already complete.
            return Ok(if journaled {
                SwapOutcome::Pending
            } else {
                SwapOutcome::Complete
            });
        }
        // The device record did not change. Drop the journal so the next
        // start cannot roll forward to records the user was not told about.
        if journaled && remove_swap_journal(store).is_err() {
            // The durable journal now owns the change: telling the user it
            // failed while the next start applies it would be worse.
            return Ok(SwapOutcome::Pending);
        }
        return Err(swap_error(error));
    }
    reseal_fault(account_id, ResealStage::BetweenFiles)?;
    if let (Some(root_old), Some(root_new)) = (root_old, root_new)
        && let Err(error) = replace_vault_record(store, root_old, root_new)
    {
        let landed = store.vault().contains_exact(root_new).unwrap_or(false);
        if !landed {
            let still_old = store
                .vault()
                .contains_exact(root_old.record())
                .unwrap_or(true);
            if still_old {
                // The device is new and the journal names the old root: this
                // is a pending success, not a failure.
                return Ok(SwapOutcome::Pending);
            }
            // Another seal replaced the root outright; this journal cannot
            // finish it and must not be retried forever.
            if remove_swap_journal(store).is_err() {
                return Ok(SwapOutcome::Pending);
            }
            return Ok(SwapOutcome::Complete);
        }
        let _ = error;
    }
    reseal_fault(account_id, ResealStage::Replaced)?;
    if journaled && remove_swap_journal(store).is_err() {
        // Both files are new; the journal only waits for the next start to
        // discard the old credentials and remove it.
        return Ok(SwapOutcome::Pending);
    }
    Ok(SwapOutcome::Complete)
}

fn replace_vault_record(
    store: &Store,
    old: &VaultSnapshot,
    new: &VaultRecord,
) -> Result<(), StoreError> {
    #[cfg(test)]
    if let Some(fault) = take_swap_fault(new.account_id(), new.kind()) {
        if fault == SwapFault::BeforeLanding {
            return Err(injected_swap_error());
        }
        store.vault().replace_exact(old, new)?;
        return Err(injected_swap_error());
    }
    store.vault().replace_exact(old, new).map(|_| ())
}

/// Finishes a two-file re-seal a crash cut short. Idempotent: a record that
/// already holds the journaled new sealing is left alone. Runs before any
/// vault status is read at start.
pub(crate) fn finish_pending_vault_reseal(store: &Store) -> Result<(), AppPasswordError> {
    let Some(journal) = read_swap_journal(store.data_dir())? else {
        return Ok(());
    };
    let device_old = VaultRecord::decode(&journal.device_old).map_err(AppPasswordError::Vault)?;
    let device_new = VaultRecord::decode(&journal.device_new).map_err(AppPasswordError::Vault)?;
    let root_old = journal
        .root_old
        .as_deref()
        .map(VaultRecord::decode)
        .transpose()
        .map_err(AppPasswordError::Vault)?;
    let root_new = journal
        .root_new
        .as_deref()
        .map(VaultRecord::decode)
        .transpose()
        .map_err(AppPasswordError::Vault)?;
    if device_old.kind() != VaultRecordKind::Device
        || device_new.kind() != VaultRecordKind::Device
        || device_old.account_id() != journal.account_id
        || device_new.account_id() != journal.account_id
        || root_old
            .as_ref()
            .is_some_and(|record| record.kind() != VaultRecordKind::Root)
        || root_new
            .as_ref()
            .is_some_and(|record| record.kind() != VaultRecordKind::Root)
        || root_old
            .as_ref()
            .is_some_and(|record| record.account_id() != journal.account_id)
        || root_new
            .as_ref()
            .is_some_and(|record| record.account_id() != journal.account_id)
        || root_old.is_some() != root_new.is_some()
    {
        return Err(AppPasswordError::Conflict);
    }
    // A later re-seal can replace both files while a stale journal survives.
    // Then the journal names neither side and must not be retried at every
    // start: drop it and keep the files as they are.
    let device_current = load_swap_record(store, &device_new)?;
    let root_current = match (&root_new, &root_old) {
        (Some(root_new), Some(_)) => load_swap_record(store, root_new)?,
        _ => None,
    };
    let device_is_stale = device_current.as_ref().is_none_or(|current| {
        !same_record(current, &device_old) && !same_record(current, &device_new)
    });
    let root_is_stale = match (root_current.as_ref(), root_old.as_ref(), root_new.as_ref()) {
        (Some(current), Some(old), Some(new)) => {
            !same_record(current, old) && !same_record(current, new)
        }
        (None, None, None) => true,
        _ => false,
    };
    if device_is_stale && root_is_stale {
        return remove_swap_journal(store);
    }
    apply_swap_record(store, &device_old, &device_new)?;
    if let (Some(root_old), Some(root_new)) = (root_old.as_ref(), root_new.as_ref()) {
        apply_swap_record(store, root_old, root_new)?;
    }
    // The old records' platform credentials open nothing on disk any more.
    // Discard them before the journal that names them goes away; a failure
    // keeps the journal for the next start to retry.
    let mut old = vec![device_old];
    if let Some(root_old) = root_old {
        old.push(root_old);
    }
    discard_old_reseal_records(&old)?;
    remove_swap_journal(store)
}

fn load_swap_record(
    store: &Store,
    record: &VaultRecord,
) -> Result<Option<VaultRecord>, AppPasswordError> {
    let key = VaultKey::new(record.account_id(), record.kind());
    match store.vault().load(key) {
        Ok(snapshot) => Ok(Some(snapshot.record().clone())),
        Err(StoreError::VaultNotFound) => Ok(None),
        Err(error) => Err(AppPasswordError::Store(error)),
    }
}

fn same_record(left: &VaultRecord, right: &VaultRecord) -> bool {
    left.encode().ok() == right.encode().ok()
}

/// Discards the old records' platform credentials off a thread with its own
/// runtime, because the sync startup cannot await the OS keystore.
fn discard_old_reseal_records(records: &[VaultRecord]) -> Result<(), AppPasswordError> {
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| -> Result<(), AppPasswordError> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| AppPasswordError::WorkerStopped)?;
            runtime.block_on(async {
                for record in records {
                    record
                        .discard_platform_credential()
                        .await
                        .map_err(AppPasswordError::Vault)?;
                }
                Ok(())
            })
        });
        handle
            .join()
            .unwrap_or(Err(AppPasswordError::WorkerStopped))
    })
}

/// Removes the journal (and its temporary) of a data directory being wiped,
/// after discarding every platform credential the journal names.
pub(crate) async fn discard_reseal_journal(data_dir: &Path) -> Result<(), AppPasswordError> {
    if let Ok(Some(journal)) = read_swap_journal(data_dir) {
        let encoded = [
            Some(journal.device_old.as_slice()),
            Some(journal.device_new.as_slice()),
            journal.root_old.as_deref(),
            journal.root_new.as_deref(),
        ];
        for encoded in encoded.into_iter().flatten() {
            if let Ok(record) = VaultRecord::decode(encoded) {
                let _ = record.discard_platform_credential().await;
            }
        }
    }
    remove_swap_journal_files(data_dir)
}

fn apply_swap_record(
    store: &Store,
    old: &VaultRecord,
    new: &VaultRecord,
) -> Result<(), AppPasswordError> {
    let key = VaultKey::new(new.account_id(), new.kind());
    let current = store.vault().load(key).map_err(AppPasswordError::Store)?;
    let current_encoded = current.record().encode().map_err(AppPasswordError::Vault)?;
    if current_encoded == new.encode().map_err(AppPasswordError::Vault)? {
        return Ok(());
    }
    if current_encoded != old.encode().map_err(AppPasswordError::Vault)? {
        return Err(AppPasswordError::Conflict);
    }
    store
        .vault()
        .replace_exact(&current, new)
        .map_err(swap_error)?;
    Ok(())
}

fn unlock_sealed_device(
    store: &Store,
    key: VaultKey,
    password: &VaultPassword,
    now_ms: u64,
) -> Result<DeviceVaultSession, VaultAccessError> {
    store.vault().unlock_device_password(key, password, now_ms)
}

impl HubApp {
    /// Opens the password-sealed root `key` on the blocking pool, as the device check does:
    /// the Argon2 key derivation never stalls a runtime worker. A panic in it unwinds here,
    /// as it would inline.
    pub(crate) async fn unlock_root_password_blocking(
        &self,
        key: VaultKey,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<RootVaultSession, VaultAccessError> {
        let store = Arc::clone(&self.store);
        let password = password.clone();
        tokio::task::spawn_blocking(move || {
            store.vault().unlock_root_password(key, &password, now_ms)
        })
        .await
        .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppPasswordError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AppPasswordError::WorkerStopped)
}

fn keystore_error(error: VaultError) -> AppPasswordError {
    match error {
        VaultError::ProtectorUnavailable => AppPasswordError::KeystoreUnavailable,
        VaultError::ProtectionFailed | VaultError::UnlockFailed => AppPasswordError::KeystoreFailed,
        error => AppPasswordError::Vault(error),
    }
}

fn keystore_access_error(error: VaultAccessError) -> AppPasswordError {
    match error {
        VaultAccessError::Vault(error) => keystore_error(error),
        VaultAccessError::Store(error) => AppPasswordError::Store(error),
    }
}

fn swap_error(error: StoreError) -> AppPasswordError {
    match error {
        StoreError::VaultConflict { .. } => AppPasswordError::Conflict,
        error => AppPasswordError::Store(error),
    }
}

// Test faults are thread-local: tests run in parallel, share an account id,
// and must not consume one another's injected failure.
#[cfg(test)]
thread_local! {
    static RESEAL_FAULTS: std::cell::RefCell<std::collections::BTreeMap<AccountId, ResealStage>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

/// Where a test makes `replace_exact` fail: before it changes the file, or
/// after it changed it (a failed parent-directory sync).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwapFault {
    BeforeLanding,
    #[cfg(windows)]
    AfterLanding,
}

#[cfg(test)]
thread_local! {
    static SWAP_FAULTS: std::cell::RefCell<Vec<((AccountId, VaultRecordKind), SwapFault)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Makes the next `replace_exact` of `kind` for `account_id` fail at `fault`.
#[cfg(all(test, windows))]
pub(crate) fn fail_next_vault_replace(
    account_id: AccountId,
    kind: VaultRecordKind,
    fault: SwapFault,
) {
    SWAP_FAULTS.with(|faults| {
        let mut faults = faults.borrow_mut();
        faults.retain(|(key, _)| *key != (account_id, kind));
        faults.push(((account_id, kind), fault));
    });
}

#[cfg(test)]
fn take_swap_fault(account_id: AccountId, kind: VaultRecordKind) -> Option<SwapFault> {
    SWAP_FAULTS.with(|faults| {
        let mut faults = faults.borrow_mut();
        let index = faults
            .iter()
            .position(|(key, _)| *key == (account_id, kind))?;
        Some(faults.remove(index).1)
    })
}

#[cfg(test)]
fn injected_swap_error() -> StoreError {
    StoreError::VaultIo {
        operation: "injected vault replace failure",
        path: std::path::PathBuf::new(),
        source: std::io::Error::other("injected vault replace failure"),
    }
}

/// Cuts the next re-seal of `account_id`'s vault short at `stage`, as a crash
/// there would (the test then reopens the store).
#[cfg(test)]
pub(crate) fn interrupt_app_password_reseal_at(account_id: AccountId, stage: ResealStage) {
    RESEAL_FAULTS.with(|faults| {
        faults.borrow_mut().insert(account_id, stage);
    });
}

#[cfg(test)]
fn reseal_fault(account_id: AccountId, stage: ResealStage) -> Result<(), AppPasswordError> {
    RESEAL_FAULTS.with(|faults| {
        let mut faults = faults.borrow_mut();
        if faults.get(&account_id) != Some(&stage) {
            return Ok(());
        }
        faults.remove(&account_id);
        Err(AppPasswordError::Store(StoreError::VaultIo {
            operation: "injected re-seal interruption",
            path: std::path::PathBuf::new(),
            source: std::io::Error::other("injected re-seal interruption"),
        }))
    })
}

#[cfg(not(test))]
fn reseal_fault(_account_id: AccountId, _stage: ResealStage) -> Result<(), AppPasswordError> {
    Ok(())
}

#[cfg(test)]
mod tests;
