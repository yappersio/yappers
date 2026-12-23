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
use std::cell::Cell;

struct MergeOfferRequest {
    id: String,
    matched: Cell<Option<bool>>,
}

tokio::task_local! { static MERGE_OFFER_REQUEST: MergeOfferRequest; }

/// A friend's copy waiting for the person's review: who keeps it and what it would add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupMergeReview {
    /// The friend's name, as the person picked them or as this device knows them.
    pub holder_name: Option<String>,
    pub preview: AccountBackupMergePreview,
}

struct MergeOffer {
    id: String,
    /// The copies the friend holds (A5): the chained one first.
    blobs: Vec<Vec<u8>>,
    review: BackupMergeReview,
}

#[derive(Default)]
pub(super) struct MergeOfferSlot {
    pending: Option<MergeOffer>,
    last_published: Option<String>,
}

impl MergeOfferSlot {
    fn publish(&mut self, offer: MergeOffer) {
        self.last_published = Some(offer.id.clone());
        self.pending = Some(offer);
    }

    fn restore_after_failure(&mut self, offer: MergeOffer) {
        if self.pending.is_none() && self.last_published.as_ref() == Some(&offer.id) {
            self.pending = Some(offer);
        }
    }
}

impl HubApp {
    /// Ask for a backup under a fresh native offer ID and return it with a matching preview.
    pub async fn request_backup_merge_offer<T, E>(
        action: impl Future<Output = Result<T, E>>,
        refusal: impl FnOnce(&'static str) -> E,
    ) -> Result<(T, Option<String>), E> {
        use hub_crypto::{EntropySource, OsEntropy};

        let mut nonce = [0; 32];
        if OsEntropy.fill(&mut nonce).is_err() {
            return Err(refusal("backup_projection_failed"));
        }
        let id = data_encoding::HEXLOWER.encode(&nonce);
        let (result, matched) = Self::with_backup_merge_offer(id.clone(), action).await;
        let response = result?;
        if matched == Some(false) {
            return Err(refusal("account_import_selection_changed"));
        }
        Ok((response, (matched == Some(true)).then_some(id)))
    }

    /// Merge or decline the offer selected by the command, with the slot's native match required.
    pub async fn act_on_backup_merge_offer<T, E>(
        id: String,
        action: impl Future<Output = Result<T, E>>,
        refusal: impl FnOnce(&'static str) -> E,
    ) -> Result<T, E> {
        if id.len() != 64
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(refusal("account_import_selection_changed"));
        }
        let (result, matched) = Self::with_backup_merge_offer(id, action).await;
        if matched == Some(false) || (matched.is_none() && result.is_ok()) {
            return Err(refusal("account_import_selection_changed"));
        }
        result
    }

    /// Shares the command's offer ID with the preview lookup and slot operation it awaits.
    /// Reports whether an offer lookup matched, if the command made one.
    async fn with_backup_merge_offer<T>(
        id: String,
        action: impl Future<Output = T>,
    ) -> (T, Option<bool>) {
        MERGE_OFFER_REQUEST
            .scope(
                MergeOfferRequest {
                    id,
                    matched: Cell::new(None),
                },
                async {
                    let result = action.await;
                    let matched = MERGE_OFFER_REQUEST
                        .try_with(|request| request.matched.get())
                        .ok()
                        .flatten();
                    (result, matched)
                },
            )
            .await
    }

    /// Supplies a verified backup fixture to swarm command tests without dialing a holder.
    #[cfg(any(test, feature = "swarm-hooks"))]
    pub fn stage_swarm_merge_offer(
        &self,
        root: &RootVaultSession,
        blob: Vec<u8>,
    ) -> Result<BackupMergeReview, AccountBackupImportError> {
        let id = MERGE_OFFER_REQUEST
            .try_with(|request| request.id.clone())
            .map_err(|_| AccountBackupImportError::Changed)?;
        let preview = self.preview_account_backup_merge(root, &blob)?;
        self.merge_offer().publish(MergeOffer {
            id,
            blobs: vec![blob],
            review: BackupMergeReview {
                holder_name: None,
                preview,
            },
        });
        self.backup_merge_review()
            .ok_or(AccountBackupImportError::Changed)
    }

    /// Fetches `holder`'s copies of this account's backup (A5: both it holds) and keeps them,
    /// with what they would add together, for the person's review.
    pub(super) async fn ask_friend_for_backup_merge(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        identity: LocalIdentity,
        holder: AccountId,
        holder_name: Option<String>,
    ) -> RestoreBackupAskOutcome {
        let Ok(offer_id) = MERGE_OFFER_REQUEST.try_with(|request| request.id.clone()) else {
            return RestoreBackupAskOutcome::Unreachable;
        };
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
        // A copy this device cannot read (a newer app sealed it) is no copy for it; the other
        // slot's is still offered.
        let (copies, previews): (Vec<_>, Vec<_>) = crate::run_store_work(|| {
            copies
                .into_iter()
                .filter_map(
                    |blob| match self.preview_account_backup_merge(root.session(), &blob) {
                        Ok(preview) => Some((blob, preview)),
                        Err(error) => {
                            tracing::warn!(?error, "backup: a friend's copy does not read here");
                            None
                        }
                    },
                )
                .unzip()
        });
        root.release();
        let Some(preview) = previews.into_iter().reduce(|mut merged, other| {
            union_preview(&mut merged, other);
            merged
        }) else {
            return RestoreBackupAskOutcome::NoCopy;
        };
        tracing::info!(
            ?holder,
            friends = preview.friends.len(),
            spaces = preview.spaces.len(),
            "backup: the friend's copy waits for the person's review"
        );
        let holder_name = holder_name.or_else(|| super::holder_name(self, identity, holder));
        self.merge_offer().publish(MergeOffer {
            id: offer_id,
            blobs: copies,
            review: BackupMergeReview {
                holder_name,
                preview,
            },
        });
        RestoreBackupAskOutcome::Review
    }

    /// The preview for the active command's exact offer, if still present.
    pub fn backup_merge_review(&self) -> Option<BackupMergeReview> {
        MERGE_OFFER_REQUEST
            .try_with(|request| {
                let slot = self.merge_offer();
                let offer = slot.pending.as_ref().filter(|offer| offer.id == request.id);
                request.matched.set(Some(offer.is_some()));
                offer.map(|offer| offer.review.clone())
            })
            .ok()
            .flatten()
    }

    /// The person's yes to the reviewed copies: each merged under the root, which opens as for
    /// the ask. A failed merge keeps the same offer for retry while it remains current.
    pub async fn merge_reviewed_backup(
        self: &Arc<Self>,
    ) -> Result<Option<AccountBackupAdoption>, AccountBackupImportError> {
        let offer = self
            .take_merge_offer()
            .ok_or(AccountBackupImportError::Changed)?;
        let merged = async {
            let identity = self
                .store()
                .local_identity()?
                .ok_or(AccountBackupImportError::NoAccount)?;
            let root = SearchRoot::open(self, identity)
                .await
                .ok_or(AccountBackupImportError::WaitingForUnlock)?;
            let merged = crate::run_store_work(|| {
                // Check both slots before writing either. Each import also checks
                // its plan under the operation lock, including changes from slot one.
                if offer.blobs.len() > 1 {
                    for blob in &offer.blobs {
                        self.check_merge_preview(root.session(), blob, &offer.review.preview)?;
                    }
                }
                let mut merged: Option<AccountBackupAdoption> = None;
                for blob in &offer.blobs {
                    let adoption =
                        self.merge_reviewed_copy(root.session(), blob, &offer.review.preview)?;
                    match &mut merged {
                        Some(merged) => merged.add(adoption),
                        None => merged = Some(adoption),
                    }
                }
                merged.ok_or(AccountBackupImportError::Changed)
            });
            root.release();
            merged
        }
        .await;
        if matches!(merged, Err(AccountBackupImportError::Changed)) {
            // The displayed scope no longer matches. Use the same stale-selection
            // response as a superseded offer and require a new preview and ID.
            let _ = MERGE_OFFER_REQUEST.try_with(|request| request.matched.set(Some(false)));
        } else if merged.is_err() {
            self.merge_offer().restore_after_failure(offer);
        }
        merged.map(Some)
    }

    /// Drops the offer only if its ID matches the command that declined it.
    pub fn decline_backup_merge(&self) {
        drop(self.take_merge_offer());
    }

    fn take_merge_offer(&self) -> Option<MergeOffer> {
        MERGE_OFFER_REQUEST
            .try_with(|request| {
                let taken = self
                    .merge_offer()
                    .pending
                    .take_if(|offer| offer.id == request.id);
                request.matched.set(Some(taken.is_some()));
                taken
            })
            .ok()
            .flatten()
    }

    fn merge_offer(&self) -> std::sync::MutexGuard<'_, MergeOfferSlot> {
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
    let mut friends: std::collections::HashSet<_> =
        preview.friends.iter().map(|f| f.account_id).collect();
    let mut spaces: std::collections::HashSet<_> = preview.spaces.iter().copied().collect();
    preview.friends.extend(
        other
            .friends
            .into_iter()
            .filter(|f| friends.insert(f.account_id)),
    );
    preview
        .spaces
        .extend(other.spaces.into_iter().filter(|room| spaces.insert(*room)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        account_state_export::ExportPreferences,
        bounded::{BoundedString, BoundedVec},
    };
    use hub_crypto::{OsEntropy, VaultPassword};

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

    fn offer(id: &str, holder: &str, blob: Vec<u8>) -> MergeOffer {
        MergeOffer {
            id: id.to_owned(),
            blobs: vec![blob],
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

    async fn publish_after_reload(app: &HubApp, first_page: MergeOffer, reloaded_page: MergeOffer) {
        // The original page's request is still running when the reloaded page gets B.
        let reloaded_id = reloaded_page.id.clone();
        app.merge_offer().publish(reloaded_page);
        let (review, matched) =
            HubApp::with_backup_merge_offer(reloaded_id, async { app.backup_merge_review() }).await;
        assert_eq!(matched, Some(true));
        assert_eq!(review.unwrap().holder_name.as_deref(), Some("B"));
        // A's response lands on the same native runtime after B's preview was displayed.
        app.merge_offer().publish(first_page);
    }

    #[tokio::test]
    async fn merge_003_stale_page_confirmation_leaves_replacement_offer() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("disposable merge offer test");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let root = app
            .open_local_root_with_password(password, unix_now_ms_saturating())
            .await
            .unwrap();
        let a = app
            .export_account_state(Some(&root), preferences(), &mut OsEntropy)
            .unwrap();
        let b = app
            .export_account_state(Some(&root), preferences(), &mut OsEntropy)
            .unwrap();
        assert_ne!(a.bytes(), b.bytes());
        let a_id = "a".repeat(64);
        let b_id = "b".repeat(64);
        publish_after_reload(
            &app,
            offer(&a_id, "A", a.bytes().to_vec()),
            offer(&b_id, "B", b.bytes().to_vec()),
        )
        .await;
        let (stale, matched) =
            HubApp::with_backup_merge_offer(b_id, app.merge_reviewed_backup()).await;
        assert_eq!(matched, Some(false));
        assert!(
            matches!(stale, Err(AccountBackupImportError::Changed)),
            "expected stale confirmation before opening the account, received {stale:?}"
        );
        assert_eq!(
            app.merge_offer().pending.as_ref().unwrap().blobs[0].as_slice(),
            a.bytes()
        );
        let (merged, matched) =
            HubApp::with_backup_merge_offer(a_id, app.merge_reviewed_backup()).await;
        assert_eq!(matched, Some(true));
        assert_eq!(
            merged.unwrap().unwrap().ciphertext_hash,
            hub_core::account_backup::decode_account_backup(a.bytes())
                .unwrap()
                .envelope
                .unsigned
                .ciphertext_hash
        );
        assert!(app.merge_offer().pending.is_none());
    }

    /// A friend keeps two copies, and the person confirms what both add together. The
    /// answer must count what both added, not only what the first one did.
    #[tokio::test]
    async fn a_merge_of_two_copies_reports_what_both_added() {
        use hub_core::account_state_export::{
            ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportContact,
        };
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("disposable merge offer test");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let root = app
            .open_local_root_with_password(password, unix_now_ms_saturating())
            .await
            .unwrap();
        let first = app
            .export_account_state(Some(&root), preferences(), &mut OsEntropy)
            .unwrap();
        // The other slot: a copy that also lists a friend this device does not have.
        let mut snapshot: AccountStateExport = hub_core::codec::decode_canonical_body(
            &root.open_account_backup(first.bytes()).unwrap(),
        )
        .unwrap();
        snapshot.contacts = BoundedVec::new(vec![ExportContact {
            peer_account: AccountId::from_bytes([23; 32]),
            state: hub_core::wire::ContactState::ACCEPTED,
            request_id: None,
        }])
        .unwrap();
        let mut version = hub_core::account_backup::decode_account_backup(first.bytes())
            .unwrap()
            .envelope
            .unsigned
            .metadata
            .backup_version;
        version.counter += 1;
        let second = root
            .seal_account_backup(
                version,
                ACCOUNT_STATE_EXPORT_SCHEMA,
                &hub_core::codec::encode_canonical_body(&snapshot).unwrap(),
                &mut OsEntropy,
            )
            .unwrap();
        let mut preview = app
            .preview_account_backup_merge(&root, first.bytes())
            .unwrap();
        union_preview(
            &mut preview,
            app.preview_account_backup_merge(&root, &second).unwrap(),
        );
        assert_eq!(preview.friends.len(), 1, "the person confirms one friend");
        let id = "a".repeat(64);
        app.merge_offer().publish(MergeOffer {
            id: id.clone(),
            blobs: vec![first.bytes().to_vec(), second],
            review: BackupMergeReview {
                holder_name: None,
                preview,
            },
        });
        let (merged, matched) =
            HubApp::with_backup_merge_offer(id, app.merge_reviewed_backup()).await;
        assert_eq!(matched, Some(true));
        let merged = merged.unwrap().unwrap();
        assert_eq!(
            merged.contacts + merged.contacts_waiting,
            1,
            "the friend the second copy brought back is missing from the answer"
        );
    }

    #[tokio::test]
    async fn merge_003_stale_page_decline_leaves_replacement_offer() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let a_id = "a".repeat(64);
        let b_id = "b".repeat(64);
        publish_after_reload(
            &app,
            offer(&a_id, "A", vec![1; 8]),
            offer(&b_id, "B", vec![2; 8]),
        )
        .await;
        let (review, matched) =
            HubApp::with_backup_merge_offer(b_id.clone(), async { app.backup_merge_review() })
                .await;
        assert!(review.is_none());
        assert_eq!(matched, Some(false));
        let (_, matched) =
            HubApp::with_backup_merge_offer(b_id, async { app.decline_backup_merge() }).await;
        assert_eq!(matched, Some(false));
        assert_eq!(app.merge_offer().pending.as_ref().unwrap().id, a_id);
        let (_, matched) =
            HubApp::with_backup_merge_offer(a_id, async { app.decline_backup_merge() }).await;
        assert_eq!(matched, Some(true));
        assert!(app.merge_offer().pending.is_none());
    }

    #[test]
    fn merge_003_failed_merge_keeps_a_newer_offer_in_charge() {
        let mut slot = MergeOfferSlot::default();
        slot.publish(offer("a", "A", vec![1; 8]));
        let first = slot.pending.take().unwrap();
        slot.publish(offer("b", "B", vec![2; 8]));
        let second = slot.pending.take().unwrap();
        slot.restore_after_failure(first);
        assert!(slot.pending.is_none());
        slot.restore_after_failure(second);
        assert_eq!(slot.pending.unwrap().id, "b");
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
        let id = "a".repeat(64);
        app.merge_offer()
            .publish(offer(&id, "Friend", vec![0xff; 8]));
        for _ in 0..2 {
            let (merged, matched) =
                HubApp::with_backup_merge_offer(id.clone(), app.merge_reviewed_backup()).await;
            assert_eq!(matched, Some(true));
            assert!(merged.is_err());
            assert_eq!(app.merge_offer().pending.as_ref().unwrap().id, id);
        }
    }
}
