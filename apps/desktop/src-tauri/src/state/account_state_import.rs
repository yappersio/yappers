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
use hub_core::account_state_export::ExportPreferences;
use serde::Serialize;
use std::path::Path;

fn error(code: &'static str) -> Error {
    Error { code }
}

/// The documents the webview captured, by key; every other document is a native setting.
const FRONTEND_DOCUMENTS: [&str; 9] = [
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
    documents: Vec<FrontendPreferenceDocumentResponse>,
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
        let _operation = self.operations.lock().await;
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
        let _operation = self.operations.lock().await;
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
        // The bounded file read runs off operations, before any key is unlocked.
        let blob = hub_app::run_store_work(|| match source {
            BackupImportSource::File(path) => {
                hub_app::read_account_backup_file(path).map_err(map_import_error)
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
            hub_app::run_store_work(|| self.app.adopt_account_backup(Some(&root), &blob))
                .map_err(map_import_error)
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
        let mut documents = Vec::new();
        for document in preferences.desktop_documents.as_slice() {
            let key = document.key.as_str();
            let value = document.value.as_str();
            if FRONTEND_DOCUMENTS.contains(&key) {
                documents.push(FrontendPreferenceDocumentResponse {
                    key: key.to_owned(),
                    value: value.to_owned(),
                });
                continue;
            }
            // An absent settings file was exported as null: nothing to apply.
            let applied = value == "null"
                || match key {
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
                    "space-names" => match serde_json::from_str(value) {
                        Ok(names) => self.syncing_spaces.restore_names(names),
                        Err(_) => false,
                    },
                    _ => false,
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
        FrontendPreferencesResponse {
            language: preferences.language.as_str().to_owned(),
            theme: preferences.theme.as_str().to_owned(),
            documents,
        }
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
        E::Malformed | E::Crypto(_) => "account_import_invalid",
        _ => "account_import_failed",
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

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
