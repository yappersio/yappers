//! Local restore-backup selection: newest by default, exact warned older choice on confirmation.
//! Provisional candidates are encrypted, session-owned and bounded to one backup file.
use super::account_state_export::AccountExportCommandError as Error;
use super::account_state_import::map_import_error;
use super::{DesktopState, StartupAccount, encode_id};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestoreBackupBinding {
    session_id: u64,
    picker_id: u64,
    attempt_generation: u64,
    account_id: hub_core::ids::AccountId,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
    endpoint_id: hub_core::ids::IrohEndpointId,
}

/// One bounded, encrypted candidate per native session. No file path or backup bytes enter
/// the webview; a fresh token binds confirmation to the exact bytes and warned journal row.
#[derive(Default)]
pub(super) struct RestoreBackupSelections {
    pub(super) next_id: u64,
    picker_id: u64,
    pub(super) settings: super::account_state_import::SettingsImportState,
    pending: Option<RestoreBackupCandidate>,
}

struct RestoreBackupCandidate {
    selection_id: String,
    binding: RestoreBackupBinding,
    review: hub_store::ReviewedBackupDecision,
    file: hub_app::AccountBackupFile,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RestoreBackupStageResponse {
    Staged {
        version_counter: String,
    },
    Older {
        selection_id: String,
        file_name: String,
        /// Filesystem label only. Selection order comes from the signed backup version.
        modified_at_ms: Option<u64>,
    },
}

fn error(code: &'static str) -> Error {
    Error { code }
}

impl DesktopState {
    /// Captured before the OS picker, without retaining an operations lock across the dialog.
    pub(crate) async fn prepare_restore_backup(
        &self,
        account_id: String,
    ) -> Result<RestoreBackupBinding, Error> {
        let _operation = self.operations.write().await;
        let _claim = self.claim_import()?;
        let mut binding = self.current_restore_backup_binding()?;
        if encode_id(binding.account_id.as_bytes()) != account_id {
            return Err(error("account_export_stale"));
        }
        let mut registry = self
            .restore_backup_selections
            .lock()
            .map_err(|_| error("account_import_failed"))?;
        registry.next_id = registry
            .next_id
            .checked_add(1)
            .ok_or_else(|| error("account_import_failed"))?;
        registry.picker_id = registry.next_id;
        registry.pending = None;
        binding.picker_id = registry.picker_id;
        Ok(binding)
    }

    fn current_restore_backup_binding(&self) -> Result<RestoreBackupBinding, Error> {
        self.require_app_unlocked()
            .map_err(|_| error("account_export_waiting_unlock"))?;
        let account = *self
            .account
            .lock()
            .map_err(|_| error("account_export_stale"))?;
        if self
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
            || !matches!(
                account,
                StartupAccount::Restoring(_) | StartupAccount::RecoveryRequired(_)
            )
        {
            return Err(error("account_export_stale"));
        }
        let status = hub_app::run_store_work(|| self.app.account_restore_status())
            .map_err(|_| error("account_export_stale"))?
            .ok_or_else(|| error("account_export_stale"))?;
        if matches!(account, StartupAccount::Restoring(owner) if owner != status.account_id)
            || matches!(account, StartupAccount::RecoveryRequired(Some(identity)) if identity.account_id() != status.account_id)
        {
            return Err(error("account_export_stale"));
        }
        Ok(RestoreBackupBinding {
            session_id: self.session_id,
            picker_id: self
                .restore_backup_selections
                .lock()
                .map_err(|_| error("account_import_failed"))?
                .picker_id,
            account_id: status.account_id,
            attempt_generation: status.attempt_generation,
            device_id: status.device_id,
            device_generation: status.device_generation,
            endpoint_id: status.endpoint_id,
        })
    }

    pub(crate) async fn stage_restore_backup(
        &self,
        binding: RestoreBackupBinding,
        path: &Path,
    ) -> Result<RestoreBackupStageResponse, Error> {
        {
            let _operation = self.operations.write().await;
            if self.current_restore_backup_binding()? != binding {
                return Err(error("account_export_stale"));
            }
        }
        let (file, modified_at_ms) = hub_app::run_store_work(|| {
            let file = hub_app::read_account_backup_file(path).map_err(map_import_error)?;
            let modified_at_ms = std::fs::metadata(path)
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
                .filter(|milliseconds| *milliseconds <= 8_640_000_000_000_000);
            Ok::<_, Error>((file, modified_at_ms))
        })?;
        {
            let _operation = self.operations.write().await;
            if self.current_restore_backup_binding()? != binding {
                return Err(error("account_export_stale"));
            }
        }
        let review = hub_app::run_store_work(|| {
            let review = self
                .app
                .review_account_backup_file_for_restore(&file.state, &file.history)?;
            if review.intent() == hub_store::BackupDecisionIntent::ConfirmOlder
                && let Some(held) = self
                    .app
                    .store()
                    .account_backup_adoptions()
                    .pending(binding.account_id)?
            {
                return self.app.review_older_account_backup_for_restore(
                    &file.state,
                    &file.history,
                    held.ciphertext_hash,
                );
            }
            Ok(review)
        })
        .map_err(map_import_error)?;
        let operation = self.operations.write().await;
        let _claim = self.claim_import()?;
        if self.current_restore_backup_binding()? != binding {
            return Err(error("account_export_stale"));
        }
        // Reserve this picker through the store compare-and-swap without blocking
        // unrelated desktop operations while the encrypted batch is written.
        drop(operation);
        if review.intent() == hub_store::BackupDecisionIntent::Current {
            let pending = hub_app::run_store_work(|| {
                self.app
                    .select_account_backup_reviewed(&review, &file.state, &file.history)
            })
            .map_err(map_import_error)?;
            return Ok(RestoreBackupStageResponse::Staged {
                version_counter: pending.backup_version.counter.to_string(),
            });
        }
        let selection_id = format!("{}:{}", self.session_id, binding.picker_id);
        self.restore_backup_selections
            .lock()
            .map_err(|_| error("account_import_failed"))?
            .pending = Some(RestoreBackupCandidate {
            selection_id: selection_id.clone(),
            binding,
            review,
            file,
        });
        Ok(RestoreBackupStageResponse::Older {
            selection_id,
            file_name: path
                .file_name()
                .map(|name| name.to_string_lossy().chars().take(255).collect())
                .unwrap_or_default(),
            modified_at_ms,
        })
    }

    /// Cancelling releases only the provisional encrypted candidate. Confirming revalidates
    /// account/session and the exact warned journal row before any local selection changes.
    pub(crate) async fn resolve_restore_backup_selection(
        &self,
        selection_id: String,
        use_older: bool,
    ) -> Result<Option<String>, Error> {
        let operation = self.operations.write().await;
        let _claim = self.claim_import()?;
        let selected = {
            let mut registry = self
                .restore_backup_selections
                .lock()
                .map_err(|_| error("account_import_failed"))?;
            if registry
                .pending
                .as_ref()
                .is_none_or(|candidate| candidate.selection_id != selection_id)
            {
                return if use_older {
                    Err(error("account_import_selection_changed"))
                } else {
                    Ok(None)
                };
            }
            registry.pending.take().expect("matched pending selection")
        };
        if !use_older {
            return Ok(None);
        }
        if self.current_restore_backup_binding()? != selected.binding {
            return Err(error("account_export_stale"));
        }
        drop(operation);
        hub_app::run_store_work(|| {
            self.app.select_account_backup_reviewed(
                &selected.review,
                &selected.file.state,
                &selected.file.history,
            )
        })
        .map(|pending| Some(pending.backup_version.counter.to_string()))
        .map_err(|failure| {
            if matches!(failure, hub_app::AccountBackupImportError::Changed) {
                error("account_import_selection_changed")
            } else {
                map_import_error(failure)
            }
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_003_b_cancel_cannot_change_a() {
        use hub_core::{account_backup::AccountBackupVersion, ids::DeviceId};
        use hub_crypto::{AccountMnemonic, OsEntropy, UnlockThrottle, VaultPassword, VaultRecord};
        let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let password = VaultPassword::new("restore-selection-binding");
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let owner = state
            .app
            .import_account(words, hub_app::InitialVaultProtector::Password(&password))
            .unwrap()
            .pending()
            .unwrap()
            .account_id;
        *state.account.lock().unwrap() = StartupAccount::Restoring(owner);
        state
            .app_unlock("restore-selection-binding".to_owned())
            .await
            .unwrap();
        let root = VaultRecord::seal_root_password(
            &AccountMnemonic::import(words).unwrap(),
            &password,
            &mut OsEntropy,
        )
        .unwrap()
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 1_000)
        .unwrap();
        let part = |counter, schema| {
            root.seal_account_backup(
                AccountBackupVersion {
                    counter,
                    author_device_id: DeviceId::from_bytes([5; 32]),
                },
                schema,
                b"opened only after restore",
                &mut OsEntropy,
            )
            .unwrap()
        };
        let a = part(3, 1);
        let b = part(2, 1);
        let ah = part(3, 2);
        let bh = part(2, 2);
        let path = directory.path().join("backup.yabk");
        let journal = state.app.store().account_backup_adoptions();
        let selected = || {
            journal
                .selected_decision(journal.restore_identity(owner).unwrap())
                .unwrap()
                .unwrap()
        };
        let account = encode_id(owner.as_bytes());
        let pick = |binding| state.stage_restore_backup(binding, &path);
        std::fs::write(&path, [&a[..], &ah[..]].concat()).unwrap();
        let binding = state.prepare_restore_backup(account.clone()).await.unwrap();
        assert!(matches!(
            pick(binding).await.unwrap(),
            RestoreBackupStageResponse::Staged { .. }
        ));
        let held = selected();
        assert_eq!(held.pending.blob(), a);
        assert_eq!(held.history, vec![ah.clone()]);
        std::fs::write(&path, [&b[..], &ah[..]].concat()).unwrap();
        assert!(
            pick(state.prepare_restore_backup(account.clone()).await.unwrap())
                .await
                .is_err()
        );
        std::fs::write(&path, [&b[..], &bh[..]].concat()).unwrap();
        for confirm in [false, true] {
            let binding = state.prepare_restore_backup(account.clone()).await.unwrap();
            let RestoreBackupStageResponse::Older { selection_id, .. } =
                pick(binding).await.unwrap()
            else {
                panic!("older file needs consent");
            };
            assert_eq!(selected().review, held.review);
            assert_eq!(selected().history, held.history);
            let result = state
                .resolve_restore_backup_selection(selection_id, confirm)
                .await
                .unwrap();
            if confirm {
                assert_eq!(result.as_deref(), Some("2"));
                assert_eq!(selected().pending.blob(), b);
                assert_eq!(selected().history, vec![bh.clone()]);
            } else {
                assert!(result.is_none());
                assert_eq!(selected().review, held.review);
                assert_eq!(selected().history, held.history);
            }
        }
        assert!(!state.app.store().has_staged_backup_history().unwrap());
    }

    #[tokio::test]
    async fn stale_restore_selection_rejects_before_opening_a_nonexistent_path() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("restore-selection-binding");
        let owner = state.app.import_account(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            hub_app::InitialVaultProtector::Password(&password),
        ).unwrap().pending().unwrap().account_id;
        *state.account.lock().unwrap() = StartupAccount::Restoring(owner);
        assert!(state.app_password_keys_sealed());
        assert!(matches!(
            state
                .prepare_restore_backup(encode_id(owner.as_bytes()))
                .await,
            Err(Error {
                code: "account_export_waiting_unlock"
            })
        ));
        let unlocked = state
            .app_unlock("restore-selection-binding".to_owned())
            .await
            .unwrap();
        assert!(matches!(
            unlocked,
            crate::state::app_lock::AppUnlock::Unlocked { .. }
        ));
        assert!(!state.app_password_keys_sealed());
        assert_eq!(state.app_locked(), Some(false));
        let binding = state
            .prepare_restore_backup(encode_id(owner.as_bytes()))
            .await
            .unwrap();
        let missing = directory.path().join("never-opened.yabk");
        assert!(!missing.exists());
        let before = state
            .app
            .store()
            .own_account_backup_versions()
            .state(owner)
            .unwrap();

        let mut old_session = binding;
        old_session.session_id = old_session.session_id.wrapping_add(1);
        assert!(matches!(
            state.stage_restore_backup(old_session, &missing).await,
            Err(Error {
                code: "account_export_stale"
            })
        ));
        *state.account.lock().unwrap() = StartupAccount::Uninitialized;
        assert!(matches!(
            state.stage_restore_backup(binding, &missing).await,
            Err(Error {
                code: "account_export_stale"
            })
        ));
        assert_eq!(
            state
                .app
                .store()
                .own_account_backup_versions()
                .state(owner)
                .unwrap(),
            before
        );
        assert!(
            state
                .app
                .store()
                .account_backup_adoptions()
                .pending(owner)
                .unwrap()
                .is_none()
        );
        assert!(
            state
                .restore_backup_selections
                .lock()
                .unwrap()
                .pending
                .is_none()
        );
    }
}
