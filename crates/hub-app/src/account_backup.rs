use hub_core::ids::AccountId;
use hub_crypto::{VaultPassword, VaultRecordKind};
use hub_store::{StoreError, StoreResult, VaultAccessError, VaultKey};
use zeroize::Zeroizing;

use crate::HubApp;

pub const BACKUP_VERIFICATION_WORDS: usize = 3;
pub const BACKUP_VERIFICATION_POSITIONS: [usize; BACKUP_VERIFICATION_WORDS] = [2, 6, 11];

impl HubApp {
    pub fn account_backup_pending(&self, account_id: AccountId) -> StoreResult<bool> {
        self.store().account_backup().pending_for(account_id)
    }

    pub fn reveal_pending_backup_windows(&self) -> Result<Zeroizing<String>, AccountBackupError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_id = self.pending_backup_account_id()?;
        let root = self.unlock_backup_root_windows(account_id)?;
        let words = root.backup_words();
        root.lock();
        Ok(words)
    }

    pub async fn reveal_pending_backup_platform_user(
        &self,
    ) -> Result<Zeroizing<String>, AccountBackupError> {
        let account_id = {
            let _backup_operation = self
                .account_backup_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.pending_backup_account_id()?
        };
        let root = self.unlock_backup_root_platform_user(account_id).await?;
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.pending_backup_account_id() {
            Ok(current) if current == account_id => {}
            Ok(_) => {
                root.lock();
                return Err(AccountBackupError::NotPending);
            }
            Err(error) => {
                root.lock();
                return Err(error);
            }
        }
        let words = root.backup_words();
        root.lock();
        Ok(words)
    }

    pub fn reveal_pending_backup_password(
        &self,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<Zeroizing<String>, AccountBackupError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_id = self.pending_backup_account_id()?;
        let root = self.unlock_backup_root_password(account_id, password, now_ms)?;
        let words = root.backup_words();
        root.lock();
        Ok(words)
    }

    #[cfg(test)]
    pub fn confirm_pending_backup_windows(
        &self,
        verification_words: [&str; BACKUP_VERIFICATION_WORDS],
    ) -> Result<(), AccountBackupError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_id = self.pending_backup_account_id()?;
        let root = self.unlock_backup_root_windows(account_id)?;
        self.confirm_unlocked_pending_backup(account_id, root, verification_words)
    }

    pub async fn confirm_pending_backup_platform_user(
        &self,
        verification_words: [&str; BACKUP_VERIFICATION_WORDS],
    ) -> Result<(), AccountBackupError> {
        let account_id = {
            let _backup_operation = self
                .account_backup_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.pending_backup_account_id()?
        };
        let root = self.unlock_backup_root_platform_user(account_id).await?;
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.pending_backup_account_id() {
            Ok(current) if current == account_id => {}
            Ok(_) => {
                root.lock();
                return Err(AccountBackupError::NotPending);
            }
            Err(error) => {
                root.lock();
                return Err(error);
            }
        }
        self.confirm_unlocked_pending_backup(account_id, root, verification_words)
    }

    #[cfg(test)]
    pub fn confirm_pending_backup_password(
        &self,
        password: &VaultPassword,
        now_ms: u64,
        verification_words: [&str; BACKUP_VERIFICATION_WORDS],
    ) -> Result<(), AccountBackupError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_id = self.pending_backup_account_id()?;
        let root = self.unlock_backup_root_password(account_id, password, now_ms)?;
        self.confirm_unlocked_pending_backup(account_id, root, verification_words)
    }

    fn pending_backup_account_id(&self) -> Result<AccountId, AccountBackupError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupError::AccountNotInitialized)?;
        if !self
            .store()
            .account_backup()
            .pending_for(identity.account_id())?
        {
            return Err(AccountBackupError::NotPending);
        }
        Ok(identity.account_id())
    }

    fn confirm_unlocked_pending_backup(
        &self,
        account_id: AccountId,
        root: hub_crypto::RootVaultSession,
        verification_words: [&str; BACKUP_VERIFICATION_WORDS],
    ) -> Result<(), AccountBackupError> {
        let words = root.backup_words();
        let matches = BACKUP_VERIFICATION_POSITIONS
            .iter()
            .zip(verification_words)
            .all(|(&position, actual)| {
                words
                    .split_whitespace()
                    .nth(position)
                    .is_some_and(|expected| expected == actual.trim())
            });
        root.lock();
        if !matches {
            return Err(AccountBackupError::VerificationMismatch);
        }

        self.store().account_backup().confirm(account_id)?;
        Ok(())
    }

    fn unlock_backup_root_windows(
        &self,
        account_id: AccountId,
    ) -> Result<hub_crypto::RootVaultSession, AccountBackupError> {
        let root = self
            .store()
            .vault()
            .unlock_root_windows(VaultKey::new(account_id, VaultRecordKind::Root))?;
        if root.root().account_id() != account_id {
            root.lock();
            return Err(AccountBackupError::RootIdentityMismatch);
        }
        Ok(root)
    }

    async fn unlock_backup_root_platform_user(
        &self,
        account_id: AccountId,
    ) -> Result<hub_crypto::RootVaultSession, AccountBackupError> {
        if let Some(root) =
            self.app_password_open_root(account_id)
                .map_err(|error| match error {
                    crate::AppPasswordError::Store(error) => AccountBackupError::Store(error),
                    crate::AppPasswordError::Vault(error) => {
                        AccountBackupError::Vault(VaultAccessError::Vault(error))
                    }
                    _ => AccountBackupError::RootIdentityMismatch,
                })?
        {
            return Ok(root);
        }
        let root = self
            .store()
            .vault()
            .unlock_root_platform_user(VaultKey::new(account_id, VaultRecordKind::Root))
            .await?;
        if root.root().account_id() != account_id {
            root.lock();
            return Err(AccountBackupError::RootIdentityMismatch);
        }
        Ok(root)
    }

    fn unlock_backup_root_password(
        &self,
        account_id: AccountId,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<hub_crypto::RootVaultSession, AccountBackupError> {
        let root = self.store().vault().unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            password,
            now_ms,
        )?;
        if root.root().account_id() != account_id {
            root.lock();
            return Err(AccountBackupError::RootIdentityMismatch);
        }
        Ok(root)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("account backup confirmation is not pending")]
    NotPending,
    #[error("account backup verification words do not match")]
    VerificationMismatch,
    #[error("unlocked root key does not match the durable local identity")]
    RootIdentityMismatch,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::{Arc, Barrier};

    use hub_crypto::VaultError;

    use super::*;
    use crate::{
        AccountInitializationError, InitialVaultProtector,
        account_initialization::AccountInitializationOutcome,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn pending_backup_survives_restart_and_confirmation_removes_it() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let outcome = app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        assert!(matches!(outcome, AccountInitializationOutcome::Ready(_)));
        let identity = outcome.account().identity();
        let original = Zeroizing::new(outcome.account().backup_words().unwrap().to_owned());
        assert!(app.account_backup_pending(identity.account_id()).unwrap());
        drop(outcome);
        drop(app);

        let reopened = HubApp::open(Some(directory.path())).unwrap();
        let resumed = reopened.reveal_pending_backup_windows().unwrap();
        assert!(resumed.as_str() == original.as_str());
        let phrase = resumed.split_whitespace().collect::<Vec<_>>();
        assert!(matches!(
            reopened.confirm_pending_backup_windows(["wrong", "wrong", "wrong"]),
            Err(AccountBackupError::VerificationMismatch)
        ));
        assert!(
            reopened
                .account_backup_pending(identity.account_id())
                .unwrap()
        );
        reopened
            .confirm_pending_backup_windows([
                phrase[BACKUP_VERIFICATION_POSITIONS[0]],
                phrase[BACKUP_VERIFICATION_POSITIONS[1]],
                phrase[BACKUP_VERIFICATION_POSITIONS[2]],
            ])
            .unwrap();
        drop(resumed);
        assert!(directory.path().join("account-backup.pending").exists());
        assert!(matches!(
            reopened.reveal_pending_backup_windows(),
            Err(AccountBackupError::NotPending)
        ));
        drop(reopened);

        let confirmed = HubApp::open(Some(directory.path())).unwrap();
        assert!(!directory.path().join("account-backup.pending").exists());
        assert!(
            !confirmed
                .account_backup_pending(identity.account_id())
                .unwrap()
        );
        assert!(matches!(
            confirmed.reveal_pending_backup_windows(),
            Err(AccountBackupError::NotPending)
        ));
    }

    #[test]
    fn password_pending_backup_requires_password_and_survives_restart() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("password-backup-test");
        let wrong_password = VaultPassword::new("wrong-password-backup-test");
        let app = HubApp::open(Some(directory.path())).unwrap();
        let outcome = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        assert!(matches!(outcome, AccountInitializationOutcome::Ready(_)));
        assert!(!outcome.account().has_backup_words());
        let identity = outcome.account().identity();
        assert!(app.account_backup_pending(identity.account_id()).unwrap());
        drop(outcome);
        drop(app);

        let reopened = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(reopened.activate_local_account().unwrap(), Some(identity));
        assert!(matches!(
            reopened.reveal_pending_backup_password(&wrong_password, 1_000),
            Err(AccountBackupError::Vault(VaultAccessError::Vault(
                VaultError::UnlockFailed
            )))
        ));
        assert_eq!(
            reopened
                .store()
                .vault()
                .load(VaultKey::new(identity.account_id(), VaultRecordKind::Root))
                .unwrap()
                .throttle()
                .consecutive_failures(),
            1
        );
        assert!(matches!(
            reopened.reveal_pending_backup_password(&password, 1_249),
            Err(AccountBackupError::Vault(VaultAccessError::Vault(
                VaultError::UnlockThrottled { retry_at_ms: 1_250 }
            )))
        ));

        let words = reopened
            .reveal_pending_backup_password(&password, 1_250)
            .unwrap();
        let phrase = words.split_whitespace().collect::<Vec<_>>();
        reopened
            .confirm_pending_backup_password(
                &password,
                1_250,
                [
                    phrase[BACKUP_VERIFICATION_POSITIONS[0]],
                    phrase[BACKUP_VERIFICATION_POSITIONS[1]],
                    phrase[BACKUP_VERIFICATION_POSITIONS[2]],
                ],
            )
            .unwrap();
        drop(words);
        assert!(
            !reopened
                .account_backup_pending(identity.account_id())
                .unwrap()
        );
        assert!(matches!(
            reopened.reveal_pending_backup_password(&password, 1_250),
            Err(AccountBackupError::NotPending)
        ));
        drop(reopened);

        let confirmed = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(confirmed.activate_local_account().unwrap(), Some(identity));
        assert!(
            !confirmed
                .account_backup_pending(identity.account_id())
                .unwrap()
        );
    }

    #[test]
    fn orphan_creation_marker_blocks_import_until_restart_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        app.store()
            .account_backup()
            .begin(AccountId::from_bytes([9; AccountId::BYTE_LEN]))
            .unwrap();
        assert!(matches!(
            app.import_account(MNEMONIC, InitialVaultProtector::WindowsUser),
            Err(AccountInitializationError::Store(
                StoreError::AccountBackupConflict
            ))
        ));
        drop(app);

        let reopened = HubApp::open(Some(directory.path())).unwrap();
        assert!(
            reopened
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap()
                .is_ready()
        );
    }

    #[test]
    fn concurrent_create_and_import_cannot_cross_bind_backup_marker() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let barrier = Arc::new(Barrier::new(2));

        let create_app = Arc::clone(&app);
        let create_barrier = Arc::clone(&barrier);
        let create = std::thread::spawn(move || {
            create_barrier.wait();
            create_app
                .create_account(InitialVaultProtector::WindowsUser)
                .is_ok()
        });
        let import_app = Arc::clone(&app);
        let import_barrier = Arc::clone(&barrier);
        let import = std::thread::spawn(move || {
            import_barrier.wait();
            import_app
                .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
                .is_ok()
        });

        assert_ne!(create.join().unwrap(), import.join().unwrap());
        drop(app);
        assert!(HubApp::open(Some(directory.path())).is_ok());
    }
}
