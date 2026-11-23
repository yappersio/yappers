//! Owner request 2026-11-06: "Get your backup from a trusted friend" on any device. Outside a
//! restore's open search, the root-signed RETRIEVE fetches the friend's copy into memory, never
//! into the adoption journal, and it is read under the root for what it would add
//! ([`HubApp::preview_account_backup_merge`]). Nothing is merged until the person confirms
//! ([`HubApp::merge_reviewed_backup`]); the merge only fills in what this device lacks.
use super::*;
use crate::{
    AccountBackupAdoption, AccountBackupImportError, AccountBackupMergePreview,
    account_backup_buddies::{FetchedBackup, fetch_backup_copy},
};

/// A friend's copy waiting for the person's review: who keeps it and what it would add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupMergeReview {
    /// The friend's name, as the person picked them or as this device knows them.
    pub holder_name: Option<String>,
    pub preview: AccountBackupMergePreview,
}

pub(super) struct MergeOffer {
    blob: Vec<u8>,
    review: BackupMergeReview,
}

impl HubApp {
    /// Fetches `holder`'s copy of this account's backup and keeps it, with what it would add, for
    /// the person's review.
    pub(super) async fn ask_friend_for_backup_merge(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        identity: LocalIdentity,
        holder: AccountId,
        holder_name: Option<String>,
    ) -> RestoreBackupAskOutcome {
        self.decline_backup_merge();
        let Some(root) = SearchRoot::open(self, identity).await else {
            return RestoreBackupAskOutcome::NeedsUnlock;
        };
        let addresses = holder_addresses(self, holder);
        tracing::info!(
            ?holder,
            devices = addresses.len(),
            "backup: the person asked a friend for the backup to merge"
        );
        let mut outcome = RestoreBackupAskOutcome::Unreachable;
        let mut copy = None;
        for address in addresses {
            let Some(address) = super::friends::dialable_candidate(self, endpoint, address) else {
                continue;
            };
            let fetched = tokio::time::timeout(
                RETRIEVE_TIMEOUT,
                fetch_backup_copy(
                    endpoint,
                    address,
                    root.session().root(),
                    identity.iroh_endpoint_id(),
                ),
            )
            .await
            .unwrap_or(FetchedBackup::Failed);
            match fetched {
                FetchedBackup::Copy(blob) => {
                    copy = Some(blob);
                    break;
                }
                FetchedBackup::NotHeld => outcome = RestoreBackupAskOutcome::NoCopy,
                FetchedBackup::Failed => {}
            }
        }
        let preview = copy.map(|blob| {
            let preview =
                crate::run_store_work(|| self.preview_account_backup_merge(root.session(), &blob));
            (blob, preview)
        });
        root.release();
        let Some((blob, preview)) = preview else {
            return outcome;
        };
        let preview = match preview {
            Ok(preview) => preview,
            Err(error) => {
                // A copy this device cannot read is no copy for it.
                tracing::warn!(?error, "backup: the friend's copy does not read here");
                return RestoreBackupAskOutcome::NoCopy;
            }
        };
        tracing::info!(
            ?holder,
            friends = preview.friends.len(),
            spaces = preview.spaces.len(),
            "backup: the friend's copy waits for the person's review"
        );
        let holder_name = holder_name.or_else(|| super::holder_name(self, identity, holder));
        *self.merge_offer() = Some(MergeOffer {
            blob,
            review: BackupMergeReview {
                holder_name,
                preview,
            },
        });
        RestoreBackupAskOutcome::Review
    }

    /// The friend's copy waiting for the person's review, if any.
    pub fn backup_merge_review(&self) -> Option<BackupMergeReview> {
        self.merge_offer()
            .as_ref()
            .map(|offer| offer.review.clone())
    }

    /// The person's yes to the reviewed copy: merged under the root, which opens as for the ask
    /// (`None` when no copy waits). A root that does not open keeps the copy for another try.
    pub async fn merge_reviewed_backup(
        self: &Arc<Self>,
    ) -> Result<Option<AccountBackupAdoption>, AccountBackupImportError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let offer = self.merge_offer().take();
        let Some(offer) = offer else {
            return Ok(None);
        };
        let Some(root) = SearchRoot::open(self, identity).await else {
            *self.merge_offer() = Some(offer);
            return Err(AccountBackupImportError::WaitingForUnlock);
        };
        let merged =
            crate::run_store_work(|| self.merge_account_backup(root.session(), &offer.blob));
        root.release();
        match merged {
            Ok(adoption) => Ok(Some(adoption)),
            Err(error) => {
                // The merge is additive and idempotent: a failed one is safe to retry with the
                // same reviewed copy, which must not be lost by the error.
                *self.merge_offer() = Some(offer);
                Err(error)
            }
        }
    }

    /// The person's no to the reviewed copy, or a new ask: the copy goes.
    pub fn decline_backup_merge(&self) {
        *self.merge_offer() = None;
    }

    fn merge_offer(&self) -> std::sync::MutexGuard<'_, Option<MergeOffer>> {
        self.account_restore
            .search
            .merge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        account_state_export::ExportPreferences,
        bounded::{BoundedString, BoundedVec},
    };

    fn preferences() -> ExportPreferences {
        ExportPreferences {
            language: BoundedString::new("en".to_owned()).unwrap(),
            theme: BoundedString::new("dark".to_owned()).unwrap(),
            requests_with_code: None,
            requests_from_spaces: None,
            protect_trusted_friends: None,
            nicknames: BoundedVec::new(Vec::new()).unwrap(),
            spaces: BoundedVec::new(Vec::new()).unwrap(),
            desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        }
    }

    /// M19: a merge that fails after a partial write must keep the reviewed copy, so the person
    /// can retry it instead of getting "nothing is pending".
    #[cfg(windows)]
    #[tokio::test]
    async fn a_failed_merge_keeps_the_reviewed_copy_for_a_retry() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap();
        *app.merge_offer() = Some(MergeOffer {
            blob: vec![0xff; 8],
            review: BackupMergeReview {
                holder_name: Some("Friend".to_owned()),
                preview: AccountBackupMergePreview {
                    created_at_ms: None,
                    friends: Vec::new(),
                    spaces: Vec::new(),
                    preferences: preferences(),
                },
            },
        });
        assert!(app.merge_reviewed_backup().await.is_err());
        assert!(
            app.backup_merge_review().is_some(),
            "the copy still waits for another try"
        );
        assert!(app.merge_reviewed_backup().await.is_err());
        assert!(app.backup_merge_review().is_some());
    }
}
