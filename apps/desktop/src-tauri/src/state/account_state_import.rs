//! Importing an encrypted local account backup (P-ACCOUNT-BACKUP).
//!
//! The account/session binding is captured before the file dialog and checked again before the
//! root unlock and before the adoption, which merges only original signed records the local
//! evidence verifies (see `hub_app::account_state_import`). Native settings the backup carries
//! apply here through their ordinary setters; the webview's own documents go back to it, and
//! the webview finishes the import once it has stored them. Until then the Store journal keeps
//! the file, so an interrupted import resumes after a restart without picking it again.
use super::account_state_export::AccountExportCommandError as Error;
use super::{
    DesktopState, DesktopStateError, StartupAccount, device_unlock::DeviceUnlockBinding, encode_id,
};
use hub_core::{account_state_export::ExportPreferences, ids::RoomId};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn error(code: &'static str) -> Error {
    Error { code }
}

/// The documents the webview captured, by key; every other document is a native setting.
pub(super) const FRONTEND_DOCUMENTS: [&str; 9] = [
    "appearance",
    "notifications",
    "notification-levels",
    "interface-sounds",
    "idle-lock",
    "link-policy",
    "voice-shortcut",
    "go-live",
    "ui-layout",
];

/// The account and unlocked session a backup action was asked under, captured before any
/// dialog or key prompt and checked again before the action changes anything.
pub(crate) struct PreparedAccountBackupAction {
    binding: DeviceUnlockBinding,
    pub(super) identity: hub_store::LocalIdentity,
}

/// Where the backup comes from: a picked file, or the journal of an interrupted import.
pub(crate) enum BackupImportSource<'a> {
    File(&'a Path),
    Pending,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendPreferenceDocumentResponse {
    key: String,
    value: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendPreferencesResponse {
    language: String,
    theme: String,
    pub(super) documents: Vec<FrontendPreferenceDocumentResponse>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupImportResponse {
    owner: String,
    version_counter: String,
    version_relation: &'static str,
    ciphertext_hash: String,
    contacts: usize,
    contacts_waiting: usize,
    contacts_failed: usize,
    omitted_preferences: u32,
    omitted_metadata: u32,
    blocks: usize,
    spaces: usize,
    records_merged: usize,
    records_left: usize,
    lanes_merged: usize,
    lanes_left: usize,
    /// The webview's documents to store, then finish; none for an older backup.
    preferences: Option<FrontendPreferencesResponse>,
    /// Native settings the backup named that did not apply.
    settings_skipped: Vec<String>,
}

impl DesktopState {
    pub(crate) async fn prepare_account_backup_action(
        &self,
        account_id: String,
    ) -> Result<PreparedAccountBackupAction, Error> {
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::BackupUnavailable)
            .await
            .map_err(|_| error("account_export_stale"))?;
        let _operation = self.operations.write().await;
        self.require_app_unlocked()
            .map_err(|_| error("account_export_waiting_unlock"))?;
        let StartupAccount::Ready(identity) = self
            .ready_account()
            .map_err(|_| error("account_export_stale"))?
        else {
            return Err(error("account_export_stale"));
        };
        if !self.device_unlock_binding_is_current(&binding)
            || account_id != encode_id(identity.account_id().as_bytes())
        {
            return Err(error("account_export_stale"));
        }
        Ok(PreparedAccountBackupAction { binding, identity })
    }

    pub(super) async fn require_account_backup_binding(
        &self,
        prepared: &PreparedAccountBackupAction,
    ) -> Result<(), Error> {
        let _operation = self.operations.write().await;
        self.require_app_unlocked()
            .map_err(|_| error("account_export_waiting_unlock"))?;
        if !self.device_unlock_binding_is_current(&prepared.binding)
            || self
                .app
                .store()
                .local_identity()
                .map_err(|_| error("account_export_stale"))?
                != Some(prepared.identity)
        {
            return Err(error("account_export_stale"));
        }
        Ok(())
    }

    pub(crate) async fn import_backup(
        &self,
        prepared: PreparedAccountBackupAction,
        source: BackupImportSource<'_>,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<BackupImportResponse, Error> {
        self.require_account_backup_binding(&prepared).await?;
        // The bounded file read runs off operations, before any key is unlocked. A file's DM
        // history parts wait in the store until the state is adopted.
        let new_restore = matches!(source, BackupImportSource::File(_));
        let blob = hub_app::run_store_work(|| match source {
            BackupImportSource::File(path) => {
                let file = hub_app::read_account_backup_file(path).map_err(map_import_error)?;
                self.app
                    .stage_account_backup_history(&file.history)
                    .map_err(map_import_error)?;
                Ok(file.state)
            }
            BackupImportSource::Pending => self
                .app
                .pending_account_backup_adoption()
                .map_err(map_import_error)?
                .map(|pending| pending.blob().to_vec())
                .ok_or_else(|| error("account_import_nothing_pending")),
        })?;
        let root = self.unlock_backup_root(prepared.identity, password).await?;
        let result = async {
            self.require_account_backup_binding(&prepared).await?;
            let adoption =
                hub_app::run_store_work(|| self.app.adopt_account_backup(Some(&root), &blob))
                    .map_err(map_import_error)?;
            // Owner decision 2026-12-05: the file's DM history comes back with it, and every
            // friend is asked once for theirs. The state stands even when this waits.
            match self.app.unlock_local_device_platform_user().await {
                Ok(device) => {
                    // The key lives only for this import and drops with it.
                    let device = device.into_shared_signing_device();
                    if let Err(error) = self
                        .app
                        .restore_backup_history(&root, &device, new_restore)
                        .await
                    {
                        tracing::warn!(?error, "account import: the DM history was not restored");
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "account import: the DM history waits for the device"
                    );
                }
            }
            Ok(adoption)
        }
        .await;
        root.lock();
        let adoption = result?;
        let mut settings_skipped = Vec::new();
        let preferences = match adoption.preferences {
            Some(preferences) => Some(
                self.install_native_preferences(&preferences, &mut settings_skipped)
                    .await,
            ),
            None => None,
        };
        use hub_app::AccountBackupVersionRelation as V;
        Ok(BackupImportResponse {
            owner: encode_id(adoption.owner.as_bytes()),
            version_counter: adoption.version.counter.to_string(),
            version_relation: match adoption.relation {
                V::NoKnownFloor => "unknown",
                V::Current => "current",
                V::Newer => "newer",
                V::Older => "older",
                V::Conflict => "conflict",
            },
            ciphertext_hash: encode_id(&adoption.ciphertext_hash),
            contacts: adoption.contacts,
            contacts_waiting: adoption.contacts_waiting,
            contacts_failed: adoption.contacts_failed,
            omitted_preferences: adoption.omitted_preferences,
            omitted_metadata: adoption.omitted_metadata,
            blocks: adoption.blocks,
            spaces: adoption.spaces,
            records_merged: adoption.account_records_merged,
            records_left: adoption.account_records_left,
            lanes_merged: adoption.lanes_merged,
            lanes_left: adoption.lanes_left,
            preferences,
            settings_skipped,
        })
    }

    /// Applies the native settings through their own setters and returns the webview's
    /// documents. A setting that does not apply is reported, never fatal.
    pub(super) async fn install_native_preferences(
        &self,
        preferences: &ExportPreferences,
        skipped: &mut Vec<String>,
    ) -> FrontendPreferencesResponse {
        for document in preferences.desktop_documents.as_slice() {
            let key = document.key.as_str();
            let value = document.value.as_str();
            // An absent settings file was exported as null: nothing to apply.
            if FRONTEND_DOCUMENTS.contains(&key) || value == "null" {
                continue;
            }
            let applied = match key {
                "space-names" => match serde_json::from_str(value) {
                    Ok(names) => self.syncing_spaces.restore_names(names),
                    Err(_) => false,
                },
                _ => self.apply_native_setting(key, value).await,
            };
            if !applied {
                skipped.push(key.to_owned());
            }
        }
        // Code review C2-03: the Spaces the backup mirrored, each behind its current guards.
        let mirrors: Vec<_> = preferences
            .spaces
            .as_slice()
            .iter()
            .filter(|space| space.mirror)
            .map(|space| space.room_id)
            .collect();
        if !mirrors.is_empty() && !self.restore_mirror_spaces(mirrors).await {
            skipped.push("space-mirrors".to_owned());
        }
        if let Some(enabled) = preferences.protect_trusted_friends
            && self.set_backup_friends_enabled(enabled).await.is_err()
        {
            skipped.push("protect-trusted-friends".to_owned());
        }
        // Backlog item 7h: who may send friend requests; a missing switch keeps its value.
        if preferences.requests_with_code.is_some() || preferences.requests_from_spaces.is_some() {
            let current = self.friend_request_sources();
            let sources = super::FriendRequestSourcesDto {
                with_code: preferences.requests_with_code.unwrap_or(current.with_code),
                from_spaces: preferences
                    .requests_from_spaces
                    .unwrap_or(current.from_spaces),
            };
            if self.set_friend_request_sources(sources).is_err() {
                skipped.push("friend-request-sources".to_owned());
            }
        }
        frontend_preferences(preferences)
    }

    /// One native settings document through its own setter; whether it applied.
    async fn apply_native_setting(&self, key: &str, value: &str) -> bool {
        match key {
            "presence-settings" => match serde_json::from_str(value) {
                Ok(settings) => self.set_presence_settings(settings).await.is_ok(),
                Err(_) => false,
            },
            "relay-settings" => match serde_json::from_str(value) {
                Ok(setting) => self.set_relay_settings(setting).await.is_ok(),
                Err(_) => false,
            },
            "mailbox-settings" => match serde_json::from_str(value) {
                Ok(setting) => self.set_mailbox_settings(setting).await.is_ok(),
                Err(_) => false,
            },
            "content-contribution" => match serde_json::from_str(value) {
                Ok(document) => self.restore_content_contribution(document).await.is_ok(),
                Err(_) => false,
            },
            _ => false,
        }
    }

    /// Whether this device never set the native setting `key`: its settings file was never
    /// written, or its policy never committed. One that cannot be read counts as set.
    fn native_setting_unset(&self, key: &str) -> bool {
        let file = match key {
            "presence-settings" => "presence-settings.json",
            "relay-settings" => "relay-settings.json",
            "mailbox-settings" => "mailbox-settings.json",
            "content-contribution" => {
                return self
                    .app
                    .store()
                    .content_resource_policy()
                    .get()
                    .is_ok_and(|record| record.revision == 0);
            }
            _ => return false,
        };
        matches!(
            self.app.store().data_dir().join(file).try_exists(),
            Ok(false)
        )
    }

    /// The native settings a merge of `preferences` fills: set in the copy, never set here.
    pub(super) fn unset_native_settings<'a>(
        &self,
        preferences: &'a ExportPreferences,
    ) -> Vec<(&'a str, &'a str)> {
        preferences
            .desktop_documents
            .as_slice()
            .iter()
            .map(|document| (document.key.as_str(), document.value.as_str()))
            .filter(|(key, value)| *value != "null" && self.native_setting_unset(key))
            .collect()
    }

    /// Owner request 2026-11-06: a merge's settings fill only what this device has not set. The
    /// native settings never set here apply through their setters; the Spaces the merge brought
    /// (`added`) get the copy's names and mirrors; the webview's documents go back for it to fill
    /// the same way. Returns them with how many native settings applied.
    pub(super) async fn fill_native_preferences(
        &self,
        preferences: &ExportPreferences,
        added: &BTreeSet<RoomId>,
        skipped: &mut Vec<String>,
    ) -> (FrontendPreferencesResponse, usize) {
        let mut filled = 0;
        for (key, value) in self.unset_native_settings(preferences) {
            if self.apply_native_setting(key, value).await {
                filled += 1;
            } else {
                skipped.push(key.to_owned());
            }
        }
        let names: BTreeMap<_, _> = space_names(preferences)
            .into_iter()
            .filter(|(room, _)| added.contains(room))
            .map(|(room, name)| (encode_id(room.as_bytes()), name))
            .collect();
        if !names.is_empty() && !self.syncing_spaces.restore_names(names) {
            skipped.push("space-names".to_owned());
        }
        let mirrors: Vec<_> = preferences
            .spaces
            .as_slice()
            .iter()
            .filter(|space| space.mirror && added.contains(&space.room_id))
            .map(|space| space.room_id)
            .collect();
        if !mirrors.is_empty() && !self.restore_mirror_spaces(mirrors).await {
            skipped.push("space-mirrors".to_owned());
        }
        (frontend_preferences(preferences), filled)
    }

    /// The webview stored the documents of the import with `ciphertext_hash`: its journal ends.
    pub(crate) async fn finish_backup_import(
        &self,
        account_id: String,
        ciphertext_hash: String,
    ) -> Result<(), Error> {
        let hash = super::scoped_spaces::decode_hex_32(&ciphertext_hash)
            .ok_or_else(|| error("account_import_invalid"))?;
        let prepared = self.prepare_account_backup_action(account_id).await?;
        self.require_account_backup_binding(&prepared).await?;
        hub_app::run_store_work(|| self.app.finish_account_backup_adoption(hash))
            .map_err(map_import_error)?;
        Ok(())
    }

    /// Whether an import is waiting to be resumed or finished.
    pub(crate) fn backup_import_pending(&self) -> Result<bool, Error> {
        self.app
            .pending_account_backup_adoption()
            .map(|pending| pending.is_some())
            .map_err(map_import_error)
    }
}

/// The webview's documents of `preferences`, with its language and theme.
pub(super) fn frontend_preferences(preferences: &ExportPreferences) -> FrontendPreferencesResponse {
    FrontendPreferencesResponse {
        language: preferences.language.as_str().to_owned(),
        theme: preferences.theme.as_str().to_owned(),
        documents: preferences
            .desktop_documents
            .as_slice()
            .iter()
            .filter(|document| FRONTEND_DOCUMENTS.contains(&document.key.as_str()))
            .map(|document| FrontendPreferenceDocumentResponse {
                key: document.key.as_str().to_owned(),
                value: document.value.as_str().to_owned(),
            })
            .collect(),
    }
}

/// The Space names `preferences` carries ("space-names", by room id); unreadable entries are
/// left out.
pub(super) fn space_names(preferences: &ExportPreferences) -> BTreeMap<RoomId, String> {
    preferences
        .desktop_documents
        .as_slice()
        .iter()
        .find(|document| document.key.as_str() == "space-names")
        .and_then(|document| {
            serde_json::from_str::<BTreeMap<String, String>>(document.value.as_str()).ok()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(room, name)| {
            super::scoped_spaces::decode_hex_32(&room).map(|room| (RoomId::from_bytes(room), name))
        })
        .collect()
}

pub(super) fn map_import_error(error_value: hub_app::AccountBackupImportError) -> Error {
    use hub_app::AccountBackupImportError as E;
    error(match error_value {
        E::WaitingForUnlock => "account_export_waiting_unlock",
        E::NoAccount => "account_export_stale",
        E::OwnerMismatch => "account_import_owner_mismatch",
        E::TooLarge => "account_import_too_large",
        E::Unsupported => "account_import_unsupported",
        E::Changed => "account_import_file_changed",
        E::Conflict => "account_import_conflict",
        E::Crypto(hub_crypto::account_backup::AccountBackupCryptoError::Format(
            hub_core::account_backup::AccountBackupFormatError::NeedsNewerApp,
        )) => "account_import_unsupported",
        E::Malformed | E::Crypto(_) => "account_import_invalid",
        _ => "account_import_failed",
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn file_003_cancel_unlock_then_resume_and_finish_the_begun_copy() {
        use hub_core::{
            account_state_export::AccountHistoryPart,
            bounded::{BoundedString, BoundedVec},
            codec::encode_canonical_body,
            dm_history::{DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryRead},
            ids::AccountId,
            wire::WireVersion,
        };
        let dir = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("local.yabk");
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let id = state.app.store().local_identity().unwrap().unwrap();
        let owner = encode_id(id.account_id().as_bytes());
        let root = state.unlock_backup_root(id, None).await.unwrap();
        let export = state
            .app
            .export_account_state(
                Some(&root),
                ExportPreferences {
                    language: BoundedString::new("en".to_owned()).unwrap(),
                    theme: BoundedString::new("system".to_owned()).unwrap(),
                    requests_with_code: None,
                    requests_from_spaces: None,
                    protect_trusted_friends: None,
                    nicknames: BoundedVec::new(vec![]).unwrap(),
                    spaces: BoundedVec::new(vec![]).unwrap(),
                    desktop_documents: BoundedVec::new(vec![]).unwrap(),
                    ext: Default::default(),
                },
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        let verified =
            hub_crypto::account_backup::verify_account_backup(export.bytes(), id.account_id())
                .unwrap();
        let header = &verified.envelope().unsigned;
        let history = AccountHistoryPart {
            version: WireVersion::new(),
            owner: id.account_id(),
            exported_at_ms: 12,
            index: 0,
            last: true,
            entries: BoundedVec::new(vec![
                DmHistoryEntry::encode(
                    1,
                    AccountId::from_bytes([4; 32]),
                    &DecodedDmHistoryEntry::Read(DmHistoryRead {
                        through_created_at_ms: 10,
                        ext: Default::default(),
                    }),
                )
                .unwrap(),
            ])
            .unwrap(),
            ext: Default::default(),
        };
        let sealed = root
            .seal_account_backup_with(
                header.metadata.backup_version,
                2,
                &encode_canonical_body(&history).unwrap(),
                header.ext.clone(),
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        root.lock();
        std::fs::write(&path, [export.bytes(), &sealed].concat()).unwrap();
        let prepared = state
            .prepare_account_backup_action(owner.clone())
            .await
            .unwrap();
        let cancelled = state
            .import_backup(
                prepared,
                BackupImportSource::File(&path),
                Some(zeroize::Zeroizing::new(String::new())),
            )
            .await;
        assert_eq!(cancelled.unwrap_err().code, "account_export_waiting_unlock");
        assert!(!state.app.store().has_staged_backup_history().unwrap());
        assert!(!state.backup_import_pending().unwrap());

        let prepared = state
            .prepare_account_backup_action(owner.clone())
            .await
            .unwrap();
        let imported = state
            .import_backup(prepared, BackupImportSource::File(&path), None)
            .await
            .unwrap();
        let first = serde_json::to_value(imported).unwrap();
        assert_eq!(first["history"]["entries"], 1);
        assert!(state.backup_import_pending().unwrap());
        let hash = first["ciphertextHash"].as_str().unwrap().to_owned();
        assert!(
            state
                .finish_backup_import(owner.clone(), hash.clone())
                .await
                .is_err()
        );
        drop(state);
        let state = DesktopState::open(Some(dir.path())).unwrap();
        let prepared = state
            .prepare_account_backup_action(owner.clone())
            .await
            .unwrap();
        let resumed = state
            .import_backup(prepared, BackupImportSource::Pending, None)
            .await
            .unwrap();
        let resumed = serde_json::to_value(resumed).unwrap();
        assert_eq!(resumed["history"]["entries"], 1);
        assert_eq!(resumed["ciphertextHash"], first["ciphertextHash"]);
        let finish_id = resumed["finishId"].as_str().unwrap().to_owned();
        assert!(
            state
                .finish_settings_import(owner.clone(), "00".repeat(32), finish_id.clone(), false)
                .await
                .is_err()
        );
        assert!(state.backup_import_pending().unwrap());
        state
            .finish_settings_import(owner, hash, finish_id, false)
            .await
            .unwrap();
        assert!(!state.backup_import_pending().unwrap());
    }

    #[tokio::test]
    async fn wrong_account_and_stale_dialog_never_read_or_adopt_backup_state() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let floor = state
            .app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        assert!(matches!(
            state.prepare_account_backup_action("ff".repeat(32)).await,
            Err(Error {
                code: "account_export_stale"
            })
        ));
        let prepared = state
            .prepare_account_backup_action(encode_id(identity.account_id().as_bytes()))
            .await
            .unwrap();
        state.shutting_down.store(true, Ordering::Release);
        let missing = dir.path().join("missing.yabk");
        let result = state
            .import_backup(prepared, BackupImportSource::File(&missing), None)
            .await;
        assert!(matches!(
            result,
            Err(Error {
                code: "account_export_stale"
            })
        ));
        assert_eq!(
            state
                .app
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            floor
        );
        assert!(
            state
                .app
                .pending_account_backup_adoption()
                .unwrap()
                .is_none()
        );
        assert_eq!(state.app.store().local_identity().unwrap(), Some(identity));
    }

    #[tokio::test]
    async fn a_backup_restores_content_contribution_and_reports_a_refused_mirror() {
        use hub_core::{
            account_state_export::{ExportPreferenceDocument, ExportSpacePreference},
            bounded::{BoundedString, BoundedVec},
            ids::RoomId,
        };
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let mut policy = state
            .app
            .store()
            .content_resource_policy()
            .get()
            .unwrap()
            .policy;
        policy.enabled = !policy.enabled;
        policy.paused = !policy.paused;
        let document = serde_json::to_string(
            &super::super::content::ContentContributionDocument::from(policy),
        )
        .unwrap();
        let preferences = ExportPreferences {
            language: BoundedString::new("en".to_owned()).unwrap(),
            theme: BoundedString::new("system".to_owned()).unwrap(),
            requests_with_code: None,
            requests_from_spaces: None,
            protect_trusted_friends: None,
            nicknames: BoundedVec::new(Vec::new()).unwrap(),
            // A Space this device is no member of: its mirror is refused, never forced on.
            spaces: BoundedVec::new(vec![ExportSpacePreference {
                room_id: RoomId::from_bytes([7; 32]),
                notification: 0,
                mirror: true,
            }])
            .unwrap(),
            desktop_documents: BoundedVec::new(vec![ExportPreferenceDocument {
                key: BoundedString::new("content-contribution".to_owned()).unwrap(),
                value: BoundedString::new(document).unwrap(),
            }])
            .unwrap(),
            ext: Default::default(),
        };
        let mut skipped = Vec::new();
        let response = state
            .install_native_preferences(&preferences, &mut skipped)
            .await;
        assert!(response.documents.is_empty());
        assert_eq!(skipped, vec!["space-mirrors".to_owned()]);
        assert_eq!(
            state
                .app
                .store()
                .content_resource_policy()
                .get()
                .unwrap()
                .policy,
            policy
        );
        assert!(state.mirror_spaces.current().is_empty());
    }
}
