use hub_core::ids::AccountId;
use hub_crypto::VaultRecordKind;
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
        let root = self.unlock_backup_root(identity.account_id())?;
        let words = root.backup_words();
        root.lock();
        Ok(words)
    }

    pub fn confirm_pending_backup_windows(
        &self,
        verification_words: [&str; BACKUP_VERIFICATION_WORDS],
    ) -> Result<(), AccountBackupError> {
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

        let root = self.unlock_backup_root(identity.account_id())?;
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

        self.store()
            .account_backup()
            .confirm(identity.account_id())?;
        Ok(())
    }

    fn unlock_backup_root(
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
                .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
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
