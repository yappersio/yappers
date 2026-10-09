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
//! Only the device vault is re-sealed. The root vault (the recovery words a
//! founding or device-admin device holds) stays with the OS keystore: the
//! account runtime reads its recovery material at every start, and pairing
//! approval and the backup flows unlock it on their own.
//! Android accounts from the former password-only initializer first migrate
//! their validated root to the OS keystore before changing or removing the
//! device password. Each swap remains individually atomic and restart-safe.
//!
//! Every re-seal is one atomic swap of the vault file
//! (`VaultRepository::replace_exact`): the old sealing stays whole until the
//! new one is durable, so a crash at any point leaves a vault that the old or
//! the new protector opens. A keystore credential the new sealing needs is
//! written before the swap; one the old sealing held is deleted after it (a
//! crash in between leaves an orphaned credential that opens nothing on
//! disk). Wrong passwords back off exponentially through the vault's own
//! unlock throttle, which lives in the vault file and so survives a restart.
//! Vaults are per device: two devices of one account keep their own
//! passwords, or none.
//!
//! Every password entry derives the deadhand's duress verifier too, when one
//! is set (test round 1, T44; see `deadhand.rs`), in the same blocking task
//! and under the same backoff: an unlock that meets the duress password
//! answers [`AppPasswordEntry::Duress`] and opens nothing, and the caller
//! wipes. A change or removal of the password treats it as a wrong one.

use std::sync::{Arc, Mutex, PoisonError};

use hub_core::ids::AccountId;
#[cfg(any(target_os = "android", all(test, windows)))]
use hub_crypto::AccountMnemonic;
use hub_crypto::{
    DeviceVaultSession, OsEntropy, RootVaultSession, UnlockThrottle, VaultError, VaultPassword,
    VaultProtectorKind, VaultRecord, VaultRecordKind,
};
use hub_store::{LocalIdentity, Store, StoreError, VaultAccessError, VaultKey};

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

/// The device vault the app password opened, and the one-at-a-time gate of
/// every password and deadhand operation.
#[derive(Default)]
pub(crate) struct AppPasswordState {
    open: Mutex<Option<UnlockedLocalDevice>>,
    open_root: Mutex<Option<RootVaultSession>>,
    pub(crate) operations: tokio::sync::Mutex<()>,
    /// Serializes the rewrites of the deadhand settings file: a presence
    /// record can race a settings change, which holds `operations`.
    pub(crate) deadhand_file: Mutex<()>,
}

/// A correct entry: the app password's open vault, or the duress password.
// Keep unlocked device material inline rather than introducing another heap-owned secret carrier.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PasswordCheck {
    App {
        device: UnlockedLocalDevice,
        root: Option<RootVaultSession>,
    },
    Duress {
        retry_at_ms: u64,
    },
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
/// keystore credential it needs is written) but before the swap, and after
/// the swap but before the old sealing's cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResealStage {
    Sealed,
    Replaced,
}

impl HubApp {
    pub fn app_password_status(&self) -> Result<AppPasswordStatus, AppPasswordError> {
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
                    .retry_not_before_ms()
                    .max(root.throttle().retry_not_before_ms()),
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
                sealed.throttle().retry_not_before_ms()
            } else {
                0
            },
        })
    }

    /// Checks `password` against the sealed device vault and opens the vault
    /// for the rest of the process (it stays open when it was). Nothing is
    /// re-sealed. A wrong entry backs the next one off. The duress password
    /// opens nothing and answers [`AppPasswordEntry::Duress`].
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
        match self.check_app_password(identity, password, now_ms).await? {
            PasswordCheck::App { device, root } => {
                self.replace_app_password_open(Some(device));
                self.replace_app_password_open_root(root);
                self.record_deadhand_unlock(now_ms);
                Ok(AppPasswordEntry::Unlocked)
            }
            PasswordCheck::Duress { .. } => Ok(AppPasswordEntry::Duress),
        }
    }

    /// Seals the device vault with `new`: from the OS keystore when no
    /// password is set (`current` must then be `None`), or from the current
    /// password, which `current` must name. The vault stays open.
    pub async fn set_app_password(
        &self,
        current: Option<VaultPassword>,
        new: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        // Android has the injected native Keystore protector; iOS still lacks
        // an adapter and must not silently fall back to a password record.
        if cfg!(target_os = "ios") {
            return Err(AppPasswordError::KeystoreUnavailable);
        }
        let _operation = self.app_password.operations.lock().await;
        let identity = self.app_password_identity()?;
        self.require_no_pending_restore()?;
        let key = device_key(identity);
        let vault_store = self.store().vault();
        let sealed = vault_store.load(key).map_err(AppPasswordError::Store)?;
        let unlocked = match (sealed.protector_kind(), current) {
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
        let data_dir = self.store().data_dir().to_path_buf();
        let (unlocked, record) = blocking(move || {
            // The duress password would otherwise open the vault instead of
            // wiping it.
            if deadhand::duress_matches(&data_dir, &new) {
                return (unlocked, Err(AppPasswordError::SameAsDuress));
            }
            let vault = unlocked.vault();
            let record = VaultRecord::seal_device_password(
                account_id,
                vault.device(),
                vault.iroh_endpoint_secret(),
                &new,
                &mut OsEntropy,
            )
            .map_err(AppPasswordError::Vault);
            (unlocked, record)
        })
        .await?;
        let record = record?;
        reseal_fault(account_id, ResealStage::Sealed)?;
        // The open vault goes in before the swap: a device unlock racing it
        // gets the open copy rather than a refusal from the new sealing.
        let previous = self.replace_app_password_open(Some(unlocked));
        if let Err(error) = vault_store.replace_exact(&sealed, &record) {
            // A swap that failed after its rename left the new sealing in
            // place, which the open vault then belongs to. The old sealing's
            // cleanup waits for a swap known to be durable.
            if !vault_store.contains_exact(&record).unwrap_or(true) {
                self.replace_app_password_open(previous);
            }
            return Err(swap_error(error));
        }
        reseal_fault(account_id, ResealStage::Replaced)?;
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
        self.record_deadhand_unlock(now_ms);
        Ok(())
    }

    /// Seals the device vault back to the OS keystore once `current` is
    /// checked. The app then works as it does without a password, so every
    /// deadhand trigger is turned off first.
    pub async fn remove_app_password(
        &self,
        current: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        if cfg!(target_os = "ios") {
            return Err(AppPasswordError::KeystoreUnavailable);
        }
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
            .unlock_with_app_password(identity, current, now_ms)
            .await?;
        self.remove_deadhand_settings()
            .map_err(AppPasswordError::TriggersOff)?;
        let account_id = identity.account_id();
        let prepared = VaultRecord::prepare_device_platform_user_async(
            account_id,
            unlocked.vault().device(),
            unlocked.vault().iroh_endpoint_secret(),
            &mut OsEntropy,
        )
        .await
        .map_err(keystore_error)?;
        // The new sealing's keystore credential is written before the swap:
        // until the swap is durable the password sealing stays in place.
        let pending = prepared.publish().await.map_err(keystore_error)?;
        if let Err(error) = reseal_fault(account_id, ResealStage::Sealed) {
            let _ = pending.discard().await;
            return Err(error);
        }
        match vault_store.replace_exact(&sealed, pending.record()) {
            Ok(_) => {
                let _record = pending.commit();
            }
            Err(error) => {
                let retained = vault_store.contains_exact(pending.record()).unwrap_or(true);
                if retained {
                    let _record = pending.commit();
                } else {
                    let _ = pending.discard().await;
                }
                return Err(swap_error(error));
            }
        }
        reseal_fault(account_id, ResealStage::Replaced)?;
        self.replace_app_password_open(None);
        unlocked.lock();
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
        if open.root().account_id() != account_id {
            return Err(AppPasswordError::AccountNotInitialized);
        }
        open.duplicate().map(Some).map_err(AppPasswordError::Vault)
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
            self.replace_app_password_open_root(Some(root));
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
        std::mem::replace(&mut *open, next)
    }

    /// Drops the password-opened recovery root while the UI is locked.
    pub fn close_app_password_root(&self) {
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
            PasswordCheck::App { device, root } => {
                if let Some(root) = root {
                    #[cfg(target_os = "android")]
                    if let Err(error) = self.migrate_legacy_password_root(identity, &root).await {
                        root.lock();
                        device.lock();
                        return Err(error);
                    }
                    root.lock();
                }
                Ok(device)
            }
            PasswordCheck::Duress { retry_at_ms } => Err(AppPasswordError::Wrong { retry_at_ms }),
        }
    }

    /// Android's former password-only initializer left a password-sealed
    /// root. Publish its platform sealing before changing the device vault:
    /// any crash then leaves the old or new device password with the same
    /// independently readable root. A validated root is required, never a
    /// cached assumption or a failed root-password result.
    #[cfg(any(target_os = "android", all(test, windows)))]
    async fn migrate_legacy_password_root(
        &self,
        identity: LocalIdentity,
        root: &RootVaultSession,
    ) -> Result<(), AppPasswordError> {
        if root.root().account_id() != identity.account_id()
            || self
                .store()
                .local_identity()
                .map_err(AppPasswordError::Store)?
                != Some(identity)
        {
            return Err(AppPasswordError::AccountNotInitialized);
        }
        let vaults = self.store().vault();
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let previous = vaults.load(key).map_err(AppPasswordError::Store)?;
        if previous.protector_kind() != VaultProtectorKind::PasswordArgon2id {
            return Err(AppPasswordError::Conflict);
        }
        let words = root.backup_words();
        let mnemonic = AccountMnemonic::import(words.as_str())
            .map_err(|_| AppPasswordError::Vault(VaultError::InvalidPayload))?;
        let pending = VaultRecord::seal_root_platform_user(&mnemonic, &mut OsEntropy)
            .await
            .map_err(keystore_error)?;
        match self.store().local_identity() {
            Ok(Some(current)) if current == identity => {}
            Ok(_) => {
                let _ = pending.discard().await;
                return Err(AppPasswordError::Conflict);
            }
            Err(error) => {
                let _ = pending.discard().await;
                return Err(AppPasswordError::Store(error));
            }
        }
        match vaults.replace_exact(&previous, pending.record()) {
            Ok(_) => {
                let _record = pending.commit();
            }
            Err(error) => {
                // A failed durability report may still have installed the
                // new record. Never remove the key that durable data owns.
                if vaults.contains_exact(pending.record()).unwrap_or(true) {
                    let _record = pending.commit();
                } else {
                    let _ = pending.discard().await;
                }
                return Err(swap_error(error));
            }
        }
        Ok(())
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
        let root_key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let store = Arc::clone(&self.store);
        let check = move || {
            let vault = unlock_sealed_device(&store, key, &password, now_ms);
            let root = if cfg!(any(target_os = "android", target_os = "ios")) {
                match store.vault().load(root_key) {
                    Ok(record)
                        if record.protector_kind() == VaultProtectorKind::PasswordArgon2id =>
                    {
                        store
                            .vault()
                            .unlock_root_password(root_key, &password, now_ms)
                            .map(Some)
                    }
                    Ok(_) | Err(StoreError::VaultNotFound) => Ok(None),
                    Err(error) => Err(VaultAccessError::Store(error)),
                }
            } else {
                Ok(None)
            };
            let throttled = matches!(
                vault,
                Err(VaultAccessError::Vault(VaultError::UnlockThrottled { .. }))
            );
            let duress = !throttled && deadhand::duress_matches(store.data_dir(), &password);
            (vault, root, duress)
        };
        match blocking(check).await? {
            (Ok(vault), Ok(root), _) => local_device::validate_unlocked(identity, vault)
                .map(|device| PasswordCheck::App { device, root })
                .map_err(Into::into),
            (Ok(_), Err(error), _) => Err(vault_access_error(error)),
            (Err(VaultAccessError::Vault(VaultError::UnlockFailed)), _, true) => {
                Ok(PasswordCheck::Duress {
                    retry_at_ms: self.password_retry_at_ms(key),
                })
            }
            (Err(error), _, _) => Err(self.password_unlock_error(key, error)),
        }
    }

    fn password_retry_at_ms(&self, key: VaultKey) -> u64 {
        self.store()
            .vault()
            .load(key)
            .map_or(0, |sealed| sealed.throttle().retry_not_before_ms())
    }

    pub(crate) fn password_unlock_error(
        &self,
        key: VaultKey,
        error: VaultAccessError,
    ) -> AppPasswordError {
        match error {
            VaultAccessError::Vault(VaultError::UnlockFailed) => AppPasswordError::Wrong {
                retry_at_ms: self.password_retry_at_ms(key),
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

fn unlock_sealed_device(
    store: &Store,
    key: VaultKey,
    password: &VaultPassword,
    now_ms: u64,
) -> Result<DeviceVaultSession, VaultAccessError> {
    store.vault().unlock_device_password(key, password, now_ms)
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

#[cfg(test)]
static RESEAL_FAULTS: Mutex<std::collections::BTreeMap<AccountId, ResealStage>> =
    Mutex::new(std::collections::BTreeMap::new());

/// Cuts the next re-seal of `account_id`'s vault short at `stage`, as a crash
/// there would (the test then reopens the store).
#[cfg(test)]
pub(crate) fn interrupt_app_password_reseal_at(account_id: AccountId, stage: ResealStage) {
    RESEAL_FAULTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(account_id, stage);
}

#[cfg(test)]
fn reseal_fault(account_id: AccountId, stage: ResealStage) -> Result<(), AppPasswordError> {
    let mut faults = RESEAL_FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
    if faults.get(&account_id) != Some(&stage) {
        return Ok(());
    }
    faults.remove(&account_id);
    Err(AppPasswordError::Store(StoreError::VaultIo {
        operation: "injected re-seal interruption",
        path: std::path::PathBuf::new(),
        source: std::io::Error::other("injected re-seal interruption"),
    }))
}

#[cfg(not(test))]
fn reseal_fault(_account_id: AccountId, _stage: ResealStage) -> Result<(), AppPasswordError> {
    Ok(())
}

#[cfg(test)]
mod tests;
