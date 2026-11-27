use std::fmt;

use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId},
};
use hub_crypto::PendingPlatformVaultRecord;
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, DeviceRecoveryMaterial, EntropyError, EntropySource,
    IrohEndpointSecret, OsEntropy, VaultError, VaultPassword, VaultRecord,
};
use hub_store::{InitialIdentity, LocalIdentity, StoreError};
use zeroize::Zeroizing;

use crate::{AccountCoreRecoveryError, HubAccountRebuildError, HubApp, RebuildAccountViewError};

#[derive(Clone, Copy, Debug)]
pub enum InitialVaultProtector<'password> {
    WindowsUser,
    Password(&'password VaultPassword),
}

pub struct InitializedAccount {
    identity: LocalIdentity,
    backup_words: Option<Zeroizing<String>>,
}

impl InitializedAccount {
    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub fn backup_words(&self) -> Option<&str> {
        self.backup_words.as_ref().map(|words| words.as_str())
    }

    #[must_use]
    pub fn has_backup_words(&self) -> bool {
        self.backup_words.is_some()
    }
}

impl fmt::Debug for InitializedAccount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InitializedAccount")
            .field("identity", &self.identity)
            .field(
                "backup_words",
                &self.backup_words.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug)]
pub enum AccountInitializationOutcome {
    Ready(InitializedAccount),
    RecoveryRequired {
        account: InitializedAccount,
        error: LocalAccountActivationError,
    },
}

impl AccountInitializationOutcome {
    #[must_use]
    pub const fn account(&self) -> &InitializedAccount {
        match self {
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => account,
        }
    }

    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    #[must_use]
    pub const fn recovery_error(&self) -> Option<&LocalAccountActivationError> {
        match self {
            Self::Ready(_) => None,
            Self::RecoveryRequired { error, .. } => Some(error),
        }
    }

    #[must_use]
    pub fn into_account(self) -> InitializedAccount {
        match self {
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => account,
        }
    }
}

impl HubApp {
    /// Creates the account with its root vault sealed by the OS keystore,
    /// and its device vault too, or (test round 1, T30) with the app
    /// password `device_password` (see `app_password.rs`).
    pub async fn create_account_platform_user(
        &self,
        device_password: Option<&VaultPassword>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mut entropy = OsEntropy;
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let mnemonic = AccountMnemonic::generate(&mut entropy)?;
        let account_id = mnemonic.derive_root_signing_key()?.account_id();
        {
            let _backup_operation = self
                .account_backup_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.store().account_backup().begin(account_id)?;
        }
        let result = self
            .initialize_account_platform_user(mnemonic, device_password, true, true, &mut entropy)
            .await;
        if result.is_err() {
            let _backup_operation = self
                .account_backup_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.abandon_account_backup(account_id);
        }
        result
    }

    /// Imports the account as `create_account_platform_user` creates one.
    pub async fn import_account_platform_user(
        &self,
        words: &str,
        device_password: Option<&VaultPassword>,
    ) -> Result<crate::AccountRestoreOutcome, AccountInitializationError> {
        let mnemonic = AccountMnemonic::import(words)?;
        let mut entropy = OsEntropy;
        self.stage_restore_platform_user(mnemonic, device_password, &mut entropy)
            .await
    }

    /// Restores the account from a root vault read out of an old data folder: the root's own
    /// recovery words feed the unchanged import path, so the result is an ordinary restored
    /// device of the same account (never a copy of the old device's lane state).
    pub async fn salvage_restore_from_root(
        &self,
        root: &hub_crypto::RootVaultSession,
        device_password: Option<&VaultPassword>,
    ) -> Result<crate::AccountRestoreOutcome, AccountInitializationError> {
        let words = root.backup_words();
        self.import_account_platform_user(words.as_str(), device_password)
            .await
    }

    /// A headless server's account (`yappers-server init`): both vaults sealed under the
    /// operator's server password, no recovery words shown and no backup reminder, since the
    /// server is rebuilt by a fresh `init` and re-invited rather than restored.
    pub fn create_server_account(
        &self,
        password: &VaultPassword,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entropy = OsEntropy;
        let mnemonic = AccountMnemonic::generate(&mut entropy)?;
        self.initialize_account(
            mnemonic,
            InitialVaultProtector::Password(password),
            false,
            false,
            &mut entropy,
        )
    }

    pub fn create_account(
        &self,
        protector: InitialVaultProtector<'_>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mut entropy = OsEntropy;

        self.create_account_with_entropy(protector, &mut entropy)
    }

    pub fn import_account(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
    ) -> Result<crate::AccountRestoreOutcome, AccountInitializationError> {
        let mnemonic = AccountMnemonic::import(words)?;
        let mut entropy = OsEntropy;
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let material = prepare_restore_material(&mnemonic, &mut entropy)?;
        let (root_vault, device_vault) = seal_vaults(
            &mnemonic,
            material.account_id,
            &material.device,
            &material.endpoint_secret,
            protector,
            &mut entropy,
        )?;
        let mut nonce = [0; 32];
        entropy.fill(&mut nonce)?;
        let pending = hub_store::PendingAccountRestore::new(
            root_vault,
            device_vault,
            material.account_id,
            material.device.device_id(),
            material.device.generation(),
            material.endpoint_id,
            nonce,
        )?;
        let status = self.store().stage_account_restore(&pending)?;
        Ok(crate::AccountRestoreOutcome::Pending(status.into()))
    }

    async fn stage_restore_platform_user(
        &self,
        mnemonic: AccountMnemonic,
        device_password: Option<&VaultPassword>,
        entropy: &mut impl EntropySource,
    ) -> Result<crate::AccountRestoreOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let material = prepare_restore_material(&mnemonic, entropy)?;
        let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(&mnemonic)?;
        let root = match device_password {
            // A restore chosen with an app password seals both vaults with it.
            Some(password) => VaultRecord::seal_root_password(&mnemonic, password, entropy)
                .map(InitialRootVault::Password)?,
            None => VaultRecord::seal_root_platform_user(&mnemonic, entropy)
                .await
                .map(InitialRootVault::Platform)?,
        };
        let device = match device_password {
            Some(password) => VaultRecord::seal_device_password_with_recovery(
                material.account_id,
                &material.device,
                &material.endpoint_secret,
                Some(&recovery),
                password,
                entropy,
            )
            .map(InitialDeviceVault::Password),
            None => VaultRecord::seal_device_platform_user_with_recovery(
                material.account_id,
                &material.device,
                &material.endpoint_secret,
                &recovery,
                entropy,
            )
            .await
            .map(InitialDeviceVault::Platform),
        };
        let device = match device {
            Ok(device) => device,
            Err(error) => {
                root.discard().await;
                return Err(error.into());
            }
        };
        let mut nonce = [0; 32];
        if let Err(error) = entropy.fill(&mut nonce) {
            discard_pending_vaults(root, device).await;
            return Err(error.into());
        }
        let pending = match hub_store::PendingAccountRestore::new(
            root.record().clone(),
            device.record().clone(),
            material.account_id,
            material.device.device_id(),
            material.device.generation(),
            material.endpoint_id,
            nonce,
        ) {
            Ok(pending) => pending,
            Err(error) => {
                discard_pending_vaults(root, device).await;
                return Err(error.into());
            }
        };
        let result = self.store().stage_account_restore(&pending);
        // A committed journal durably owns the platform credentials even when later file recovery failed.
        let owned = self
            .store()
            .pending_restore_material()
            .map(|stored| {
                stored.is_some_and(|stored| {
                    match (
                        stored.root_vault().encode(),
                        pending.root_vault().encode(),
                        stored.device_vault().encode(),
                        pending.device_vault().encode(),
                    ) {
                        (
                            Ok(stored_root),
                            Ok(pending_root),
                            Ok(stored_device),
                            Ok(pending_device),
                        ) => stored_root == pending_root && stored_device == pending_device,
                        // Do not discard platform credentials when durable ownership is uncertain.
                        _ => true,
                    }
                })
            })
            .unwrap_or(true);
        if owned {
            root.commit();
            device.commit();
        } else {
            discard_pending_vaults(root, device).await;
        }
        let status = result?;
        if let Some(password) = device_password {
            // Staging already committed. A failed unlock leaves an honest pending
            // account for the existing password gate rather than undoing its journal.
            let _ = self
                .remember_initial_restore_password(&pending, password)
                .await;
        }
        Ok(crate::AccountRestoreOutcome::Pending(status.into()))
    }

    pub fn activate_local_account(
        &self,
    ) -> Result<Option<LocalIdentity>, LocalAccountActivationError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        self.activate_account(identity.account_id())?;
        Ok(Some(identity))
    }

    fn create_account_with_entropy(
        &self,
        protector: InitialVaultProtector<'_>,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mnemonic = AccountMnemonic::generate(entropy)?;
        let account_id = mnemonic.derive_root_signing_key()?.account_id();
        self.store().account_backup().begin(account_id)?;
        let result = self.initialize_account(
            mnemonic,
            protector,
            matches!(protector, InitialVaultProtector::WindowsUser),
            true,
            entropy,
        );
        if result.is_err() {
            self.abandon_account_backup(account_id);
        }
        result
    }

    /// Code review C2-01: a create that failed before its install began drops its backup
    /// reminder, so a retry in this process is not refused. The caller holds the backup
    /// operation lock; the store keeps a reminder an install or a vault may own.
    fn abandon_account_backup(&self, account_id: AccountId) {
        if let Err(error) = self.store().account_backup().abandon(account_id) {
            tracing::warn!(
                ?error,
                "a failed create's backup reminder stays until restart"
            );
        }
    }

    #[cfg(test)]
    fn create_seeded_account_with_entropy(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mnemonic = AccountMnemonic::import(words)?;
        self.initialize_account(mnemonic, protector, false, false, entropy)
    }

    /// Explicit fresh-account setup for fixtures that need a known root. This uses
    /// the normal create initializer; it is never a branch of the user restore API.
    #[cfg(test)]
    pub(crate) fn create_seeded_account_fixture(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        self.create_seeded_account_with_entropy(words, protector, &mut OsEntropy)
    }

    /// A seeded account under `password` whose device and root stay open for this process, as
    /// a new account's do: the network and the recovery service start on any platform.
    #[cfg(test)]
    pub(crate) fn create_seeded_password_account_fixture(
        &self,
        words: &str,
        password: &hub_crypto::VaultPassword,
    ) -> AccountInitializationOutcome {
        let outcome = self
            .create_seeded_account_fixture(words, InitialVaultProtector::Password(password))
            .unwrap();
        let identity = outcome.account().identity();
        let device = self
            .store()
            .vault()
            .load(hub_store::VaultKey::new(
                identity.account_id(),
                hub_crypto::VaultRecordKind::Device,
            ))
            .unwrap();
        self.open_initial_app_password_vault(identity, device.record(), password)
            .unwrap();
        outcome
    }

    #[cfg(all(test, windows))]
    pub(crate) async fn create_seeded_account_platform_fixture(
        &self,
        words: &str,
        device_password: Option<&VaultPassword>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        self.initialize_account_platform_user(
            AccountMnemonic::import(words)?,
            device_password,
            false,
            false,
            &mut OsEntropy,
        )
        .await
    }

    fn initialize_account(
        &self,
        mnemonic: AccountMnemonic,
        protector: InitialVaultProtector<'_>,
        reveal_backup: bool,
        backup_pending: bool,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let material = prepare_account_material(&mnemonic, entropy)?;
        let (root_vault, device_vault) = seal_vaults(
            &mnemonic,
            material.account_id,
            &material.device,
            &material.endpoint_secret,
            protector,
            entropy,
        )?;
        let backup_words = reveal_backup.then(|| mnemonic.expose_words());
        let identity =
            InitialIdentity::new(root_vault, device_vault, material.authorization.clone())?;
        self.install_and_activate_account(identity, &material, backup_words, backup_pending)
    }

    // The platform protector seals the recovery root and, unless an app
    // password is chosen, the device vault on every supported platform.
    async fn initialize_account_platform_user(
        &self,
        mnemonic: AccountMnemonic,
        device_password: Option<&VaultPassword>,
        reveal_backup: bool,
        backup_pending: bool,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let material = prepare_account_material(&mnemonic, entropy)?;
        let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(&mnemonic)?;
        let root_vault = match device_password {
            // An account created with an app password seals both vaults with it.
            Some(password) => VaultRecord::seal_root_password(&mnemonic, password, entropy)
                .map(InitialRootVault::Password)?,
            None => VaultRecord::seal_root_platform_user(&mnemonic, entropy)
                .await
                .map(InitialRootVault::Platform)?,
        };
        let sealed_device = match device_password {
            Some(password) => VaultRecord::seal_device_password_with_recovery(
                material.account_id,
                &material.device,
                &material.endpoint_secret,
                Some(&recovery),
                password,
                entropy,
            )
            .map(InitialDeviceVault::Password),
            None => VaultRecord::seal_device_platform_user_with_recovery(
                material.account_id,
                &material.device,
                &material.endpoint_secret,
                &recovery,
                entropy,
            )
            .await
            .map(InitialDeviceVault::Platform),
        };
        let device_vault = match sealed_device {
            Ok(vault) => vault,
            Err(error) => {
                let _ = root_vault.discard().await;
                return Err(error.into());
            }
        };
        let backup_words = reveal_backup.then(|| mnemonic.expose_words());
        let identity = match InitialIdentity::new(
            root_vault.record().clone(),
            device_vault.record().clone(),
            material.authorization.clone(),
        ) {
            Ok(identity) => identity,
            Err(error) => {
                discard_pending_vaults(root_vault, device_vault).await;
                return Err(error.into());
            }
        };

        let (install_result, installation_started) = {
            let _backup_operation = self
                .account_backup_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match self.store().local_identity() {
                Ok(None) => (
                    self.install_initial_account(&identity, backup_pending),
                    true,
                ),
                Ok(Some(_)) => (Err(StoreError::IdentityInitConflict.into()), false),
                Err(error) => (Err(error.into()), false),
            }
        };
        if !installation_started {
            discard_pending_vaults(root_vault, device_vault).await;
            return match install_result {
                Err(error) => Err(error),
                Ok(()) => unreachable!("installation did not start"),
            };
        }

        // Once installation starts, its journal may durably own both credentials
        // even when recovery reports an error. Retain only when durable state owns them.
        if let Err(error) = install_result {
            if self
                .store()
                .owns_initial_identity_vaults(&identity)
                .unwrap_or(true)
            {
                root_vault.commit();
                device_vault.commit();
            } else {
                discard_pending_vaults(root_vault, device_vault).await;
            }
            return Err(error);
        }
        root_vault.commit();
        let device_record = device_vault.record().clone();
        device_vault.commit();
        let outcome = self.finish_account_activation(&material, backup_words)?;
        if let Some(password) = device_password {
            // The new account starts unlocked, as after a password entry.
            // Should this fail, the account is whole all the same: its device
            // waits for the password as after a restart.
            let _ = self.open_initial_app_password_vault(
                outcome.account().identity(),
                &device_record,
                password,
            );
        }
        Ok(outcome)
    }

    fn install_and_activate_account(
        &self,
        identity: InitialIdentity,
        material: &InitialAccountMaterial,
        backup_words: Option<Zeroizing<String>>,
        backup_pending: bool,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        self.install_initial_account(&identity, backup_pending)?;
        self.finish_account_activation(material, backup_words)
    }

    fn install_initial_account(
        &self,
        identity: &InitialIdentity,
        backup_pending: bool,
    ) -> Result<(), AccountInitializationError> {
        if backup_pending {
            self.store()
                .install_initial_identity_with_backup(identity)?;
        } else {
            self.store().install_initial_identity(identity)?;
        }
        Ok(())
    }

    fn finish_account_activation(
        &self,
        material: &InitialAccountMaterial,
        backup_words: Option<Zeroizing<String>>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountInitializationError::IdentityMarkerMissing)?;
        if identity.account_id() != material.account_id
            || identity.device_id() != material.device.device_id()
            || identity.device_generation() != material.device.generation()
            || identity.iroh_endpoint_id() != material.endpoint_id
        {
            return Err(AccountInitializationError::IdentityMarkerMismatch);
        }
        let account = InitializedAccount {
            identity,
            backup_words,
        };
        Ok(match self.activate_account(material.account_id) {
            Ok(()) => AccountInitializationOutcome::Ready(account),
            Err(error) => AccountInitializationOutcome::RecoveryRequired { account, error },
        })
    }

    fn activate_account(&self, account_id: AccountId) -> Result<(), LocalAccountActivationError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(LocalAccountActivationError::IdentityUnavailable)?;
        if identity.account_id() != account_id {
            return Err(LocalAccountActivationError::IdentityMismatch);
        }
        self.recover_local_account_core_document(identity)?;
        self.recover_pending_relationship_publications_for_activation(account_id)?;
        run_after_relationship_publication_preflight_hook(self, account_id);
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.rebuild_activation_account_view(account_id)?;
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.rebuild_account(account_id, &[])?;
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.clear_pending_relationship_publication_error(account_id)
            .map_err(|_| crate::RelationshipPublicationActivationRecoveryError::OwnerUnavailable)?;
        Ok(())
    }

    /// Rebuilds the account view for activation. A marker left for the full network (AP-4)
    /// keeps its publication gate, which refuses an ordinary rebuild (SW-23); activation then
    /// goes on without a published view and reads fold the complete evidence for reading
    /// (`account_projection`) until the network completes the marker and publishes its own.
    fn rebuild_activation_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<(), LocalAccountActivationError> {
        match self.rebuild_account_view_with_candidate_retry(account_id) {
            Ok(_) => Ok(()),
            Err(error)
                if error.publication_in_flight()
                    && crate::relationship_publication::first_pending_for_activation(
                        self.store(),
                        account_id,
                    )?
                    .is_some() =>
            {
                tracing::warn!(
                    ?account_id,
                    "a relationship publication waits for the network; activation goes on without publishing its view"
                );
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Rebuilds the account-view checkpoint during activation, again when a
    /// concurrent writer of the account's evidence makes its publication lose
    /// (`retry_view_publication`).
    fn rebuild_account_view_with_candidate_retry(
        &self,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        crate::account_view_publication::retry_view_publication(|| {
            #[cfg(test)]
            if consume_forced_activation_candidate_changed(account_id) {
                return Err(activation_candidate_changed_view_error());
            }
            self.rebuild_account_view(account_id)
        })
    }
}

#[cfg(test)]
static FORCED_ACTIVATION_CANDIDATE_CHANGED_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
static FORCED_ACTIVATION_CANDIDATE_CHANGED_STATE: std::sync::Mutex<
    ForcedActivationCandidateChangedState,
> = std::sync::Mutex::new(ForcedActivationCandidateChangedState {
    account_id: None,
    remaining: 0,
});

#[cfg(test)]
struct ForcedActivationCandidateChangedState {
    account_id: Option<AccountId>,
    remaining: usize,
}

#[cfg(test)]
pub(crate) struct ForcedActivationCandidateChangedGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for ForcedActivationCandidateChangedGuard {
    fn drop(&mut self) {
        let mut state = FORCED_ACTIVATION_CANDIDATE_CHANGED_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.account_id = None;
        state.remaining = 0;
    }
}

/// Forces the next `times` account-view rebuilds performed by
/// `rebuild_account_view_with_candidate_retry` for `account_id` to fail with
/// a CAS `CandidateChanged` conflict, exactly like a concurrent account-view
/// writer would. Scoped to one account at a time; the guard clears the force
/// on drop.
#[cfg(test)]
pub(crate) fn force_activation_candidate_changed(
    account_id: AccountId,
    times: usize,
) -> ForcedActivationCandidateChangedGuard {
    let lock = FORCED_ACTIVATION_CANDIDATE_CHANGED_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut state = FORCED_ACTIVATION_CANDIDATE_CHANGED_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.account_id = Some(account_id);
    state.remaining = times;
    drop(state);
    ForcedActivationCandidateChangedGuard { _lock: lock }
}

#[cfg(test)]
fn consume_forced_activation_candidate_changed(account_id: AccountId) -> bool {
    let mut state = FORCED_ACTIVATION_CANDIDATE_CHANGED_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.account_id != Some(account_id) || state.remaining == 0 {
        return false;
    }
    state.remaining -= 1;
    true
}

#[cfg(test)]
fn activation_candidate_changed_view_error() -> RebuildAccountViewError {
    RebuildAccountViewError::Store(hub_store::AccountViewCheckpointStoreError::CandidateChanged)
}

struct InitialAccountMaterial {
    account_id: AccountId,
    device: DeviceKeyBundle,
    endpoint_secret: IrohEndpointSecret,
    endpoint_id: IrohEndpointId,
    authorization: hub_core::governance::GovernanceEnvelope,
}

/// Credentials are prepared before discovery. This carries no governance record and
/// therefore cannot establish a second root while existing history is unavailable.
struct RestoreAccountMaterial {
    account_id: AccountId,
    device: DeviceKeyBundle,
    endpoint_secret: IrohEndpointSecret,
    endpoint_id: IrohEndpointId,
}

fn prepare_restore_material(
    mnemonic: &AccountMnemonic,
    entropy: &mut impl EntropySource,
) -> Result<RestoreAccountMaterial, AccountInitializationError> {
    let account_id = mnemonic.derive_root_signing_key()?.account_id();
    let device = DeviceKeyBundle::generate(1, entropy)?;
    let endpoint_secret = IrohEndpointSecret::generate(entropy)?;
    let endpoint_id = endpoint_id(&endpoint_secret);
    Ok(RestoreAccountMaterial {
        account_id,
        device,
        endpoint_secret,
        endpoint_id,
    })
}

fn prepare_account_material(
    mnemonic: &AccountMnemonic,
    entropy: &mut impl EntropySource,
) -> Result<InitialAccountMaterial, AccountInitializationError> {
    let root = mnemonic.derive_root_signing_key()?;
    let RestoreAccountMaterial {
        account_id,
        device,
        endpoint_secret,
        endpoint_id,
    } = prepare_restore_material(mnemonic, entropy)?;
    let authorization = root.authorize_device(
        &device,
        endpoint_id,
        GovernanceRefs::new(Vec::new()).expect("an empty governance frontier is bounded"),
        0,
    )?;
    Ok(InitialAccountMaterial {
        account_id,
        device,
        endpoint_secret,
        endpoint_id,
        authorization,
    })
}

/// The device vault of an account created or imported for the platform user:
/// sealed by the OS keystore, or (test round 1, T30) by the app password.
enum InitialRootVault {
    Platform(PendingPlatformVaultRecord),
    Password(VaultRecord),
}

impl InitialRootVault {
    fn record(&self) -> &VaultRecord {
        match self {
            Self::Platform(pending) => pending.record(),
            Self::Password(record) => record,
        }
    }

    fn commit(self) {
        if let Self::Platform(pending) = self {
            let _record = pending.commit();
        }
    }

    async fn discard(self) {
        if let Self::Platform(pending) = self {
            let _ = pending.discard().await;
        }
    }
}

enum InitialDeviceVault {
    Platform(PendingPlatformVaultRecord),
    Password(VaultRecord),
}

impl InitialDeviceVault {
    fn record(&self) -> &VaultRecord {
        match self {
            Self::Platform(pending) => pending.record(),
            Self::Password(record) => record,
        }
    }

    fn commit(self) {
        if let Self::Platform(pending) = self {
            let _record = pending.commit();
        }
    }

    async fn discard(self) {
        if let Self::Platform(pending) = self {
            let _ = pending.discard().await;
        }
    }
}

async fn discard_pending_vaults(root: InitialRootVault, device: InitialDeviceVault) {
    root.discard().await;
    device.discard().await;
}

#[cfg(test)]
type AfterRelationshipPublicationPreflightHook = Box<dyn FnOnce(&HubApp) + Send + 'static>;

/// The hook is process-global while tests run in parallel and share seeded accounts, so it is
/// keyed by the app's own data directory as well as the account: another test activating the
/// same account in its own app must neither consume it nor run it.
#[cfg(test)]
type AfterRelationshipPublicationPreflightSlot = (
    std::path::PathBuf,
    AccountId,
    AfterRelationshipPublicationPreflightHook,
);

#[cfg(test)]
static AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK: std::sync::OnceLock<
    std::sync::Mutex<Vec<AfterRelationshipPublicationPreflightSlot>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_after_relationship_publication_preflight_hook(
    app: &HubApp,
    account_id: AccountId,
    hook: AfterRelationshipPublicationPreflightHook,
) {
    AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .expect("account activation test hook lock")
        .push((app.data_dir().to_path_buf(), account_id, hook));
}

#[cfg(test)]
fn run_after_relationship_publication_preflight_hook(app: &HubApp, account_id: AccountId) {
    let hook = {
        let mut slots = AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK
            .get_or_init(|| std::sync::Mutex::new(Vec::new()))
            .lock()
            .expect("account activation test hook lock");
        slots
            .iter()
            .position(|(data_dir, target_account, _)| {
                *target_account == account_id && data_dir == app.data_dir()
            })
            .map(|position| slots.swap_remove(position).2)
    };
    if let Some(hook) = hook {
        hook(app);
    }
}

#[cfg(not(test))]
fn run_after_relationship_publication_preflight_hook(_app: &HubApp, _account_id: AccountId) {}

fn endpoint_id(secret: &IrohEndpointSecret) -> IrohEndpointId {
    let bytes = secret.to_bytes();
    let secret = hub_net::IrohSecretKey::from_bytes(&bytes);
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn seal_vaults(
    mnemonic: &AccountMnemonic,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_secret: &IrohEndpointSecret,
    protector: InitialVaultProtector<'_>,
    entropy: &mut impl EntropySource,
) -> Result<(VaultRecord, VaultRecord), AccountInitializationError> {
    let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(mnemonic)?;
    match protector {
        InitialVaultProtector::WindowsUser => Ok((
            VaultRecord::seal_root_windows(mnemonic, entropy)?,
            VaultRecord::seal_device_windows_with_recovery(
                account_id,
                device,
                endpoint_secret,
                Some(&recovery),
                entropy,
            )?,
        )),
        // The app password protects both vaults, not only the device's.
        InitialVaultProtector::Password(password) => Ok((
            VaultRecord::seal_root_password(mnemonic, password, entropy)?,
            VaultRecord::seal_device_password_with_recovery(
                account_id,
                device,
                endpoint_secret,
                Some(&recovery),
                password,
                entropy,
            )?,
        )),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountInitializationError {
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("durable initial identity marker is missing")]
    IdentityMarkerMissing,
    #[error("durable initial identity marker does not match generated device material")]
    IdentityMarkerMismatch,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalAccountActivationError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("local identity is unavailable during account activation")]
    IdentityUnavailable,
    #[error("local identity does not match the account being activated")]
    IdentityMismatch,
    #[error("local account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
    #[error("initial account-view publication failed")]
    View(#[source] Box<RebuildAccountViewError>),
    #[error("pending relationship publication recovery failed")]
    RelationshipPublicationRecovery(
        #[source] Box<crate::RelationshipPublicationActivationRecoveryError>,
    ),
    #[error("initial account runtime rebuild failed")]
    Runtime(#[source] Box<HubAccountRebuildError>),
}

impl From<AccountCoreRecoveryError> for LocalAccountActivationError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}

impl From<RebuildAccountViewError> for LocalAccountActivationError {
    fn from(error: RebuildAccountViewError) -> Self {
        Self::View(Box::new(error))
    }
}

impl From<crate::RelationshipPublicationActivationRecoveryError> for LocalAccountActivationError {
    fn from(error: crate::RelationshipPublicationActivationRecoveryError) -> Self {
        Self::RelationshipPublicationRecovery(Box::new(error))
    }
}

impl From<HubAccountRebuildError> for LocalAccountActivationError {
    fn from(error: HubAccountRebuildError) -> Self {
        Self::Runtime(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
