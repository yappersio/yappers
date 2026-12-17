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
    /// The copies the friend holds (A5): the chained one first.
    blobs: Vec<Vec<u8>>,
    review: BackupMergeReview,
}

impl HubApp {
    /// Fetches `holder`'s copies of this account's backup (A5: both it holds) and keeps them,
    /// with what they would add together, for the person's review.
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
        let mut copies = Vec::new();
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
                FetchedBackup::Copies(blobs) => {
                    copies = blobs;
                    break;
                }
                FetchedBackup::NotHeld => outcome = RestoreBackupAskOutcome::NoCopy,
                FetchedBackup::Failed => {}
            }
        }
        if copies.is_empty() {
            root.release();
            return outcome;
        }
        let preview = crate::run_store_work(|| -> Result<_, AccountBackupImportError> {
            let mut previews = copies
                .iter()
                .map(|blob| self.preview_account_backup_merge(root.session(), blob));
            let mut preview = previews
                .next()
                .unwrap_or(Err(AccountBackupImportError::Changed))?;
            for other in previews {
                union_preview(&mut preview, other?);
            }
            Ok(preview)
        });
        root.release();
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
            blobs: copies,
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

    /// The person's yes to the reviewed copies: each merged under the root, which opens as for
    /// the ask (`None` when no copy waits); the counts are the chained copy's. A root that does
    /// not open keeps the copies for another try.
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
        let merged = crate::run_store_work(|| {
            let mut first = None;
            for blob in &offer.blobs {
                let adoption = self.merge_account_backup(root.session(), blob)?;
                first.get_or_insert(adoption);
            }
            first.ok_or(AccountBackupImportError::Changed)
        });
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

/// What two copies would add together: every friend and Space either brings back, once; the
/// first copy's preferences.
fn union_preview(preview: &mut AccountBackupMergePreview, other: AccountBackupMergePreview) {
    preview.created_at_ms = preview.created_at_ms.max(other.created_at_ms);
    for friend in other.friends {
        if !preview
            .friends
            .iter()
            .any(|known| known.account_id == friend.account_id)
        {
            preview.friends.push(friend);
        }
    }
    for space in other.spaces {
        if !preview.spaces.contains(&space) {
            preview.spaces.push(space);
        }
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

    fn offer(holder: &str, blob: u8) -> MergeOffer {
        MergeOffer {
            blobs: vec![vec![blob; 8]],
            review: BackupMergeReview {
                holder_name: Some(holder.to_owned()),
                preview: AccountBackupMergePreview {
                    created_at_ms: None,
                    friends: Vec::new(),
                    spaces: Vec::new(),
                    preferences: preferences(),
                },
            },
        }
    }

    fn publish_after_reload(app: &HubApp) {
        // The original page's request is still running when the reloaded page gets B.
        *app.merge_offer() = Some(offer("B", 2));
        assert_eq!(
            app.backup_merge_review().unwrap().holder_name.as_deref(),
            Some("B")
        );
        // A's response lands on the same native runtime after B's preview was displayed.
        *app.merge_offer() = Some(offer("A", 1));
    }

    #[tokio::test]
    async fn merge_003_stale_page_confirmation_leaves_replacement_offer() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        publish_after_reload(&app);
        let stale = app.merge_reviewed_backup().await;
        assert!(
            matches!(stale, Err(AccountBackupImportError::Changed)),
            "expected stale confirmation before opening the account, received {stale:?}"
        );
        assert_eq!(app.merge_offer().as_ref().unwrap().blobs, vec![vec![1; 8]]);
    }

    #[test]
    fn merge_003_stale_page_decline_leaves_replacement_offer() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        publish_after_reload(&app);
        app.decline_backup_merge();
        assert_eq!(
            app.backup_merge_review().and_then(|review| review.holder_name),
            Some("A".to_owned())
        );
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
        *app.merge_offer() = Some(offer("Friend", 0xff));
        assert!(app.merge_reviewed_backup().await.is_err());
        assert!(
            app.backup_merge_review().is_some(),
            "the copy still waits for another try"
        );
        assert!(app.merge_reviewed_backup().await.is_err());
        assert!(app.backup_merge_review().is_some());
    }
}
