//! Desktop-owned preference capture and exact account/session binding for local export.
use super::{
    DesktopState, DesktopStateError, StartupAccount, device_unlock::DeviceUnlockBinding, encode_id,
    now_ms,
};
use hub_core::{
    account_state_export::{ExportPreferenceDocument, ExportPreferences, ExportSpacePreference},
    bounded::{BoundedString, BoundedVec},
    codec::OpaqueExtensions,
};
use hub_crypto::{OsEntropy, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// The native settings files an account backup carries. A user secret (the GIF
/// provider key) is deliberately not here: it lives only on this device.
pub(super) const EXPORTED_NATIVE_SETTINGS_FILES: [(&str, &str); 2] = [
    ("relay-settings", "relay-settings.json"),
    ("mailbox-settings", "mailbox-settings.json"),
];

#[derive(Debug, Serialize)]
pub struct AccountExportCommandError {
    pub(crate) code: &'static str,
}
fn error(code: &'static str) -> AccountExportCommandError {
    AccountExportCommandError { code }
}
// Serialized too: the latest capture is kept for background backups (`backup_production.rs`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrontendPreferenceDocument {
    key: String,
    value: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrontendSpacePreference {
    space_id: String,
    notification: u8,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountExportInput {
    account_id: String,
    language: String,
    theme: String,
    documents: Vec<FrontendPreferenceDocument>,
    spaces: Vec<FrontendSpacePreference>,
}
impl AccountExportInput {
    pub(super) fn account_id(&self) -> &str {
        &self.account_id
    }
    /// The capture's own bounds; each document is checked again when a backup is sealed.
    pub(super) fn validate_bounds(&self) -> Result<(), AccountExportCommandError> {
        if self.documents.len() > 16
            || self.spaces.len() > 4096
            || self.language.len() > 32
            || self.theme.len() > 32
            || self
                .documents
                .iter()
                .any(|document| document.key.len() > 64 || document.value.len() > 512 * 1024)
        {
            return Err(error("account_export_preferences_invalid"));
        }
        Ok(())
    }
}
pub(crate) struct PreparedDesktopAccountExport {
    binding: DeviceUnlockBinding,
    account_id: String,
    language: String,
    theme: String,
    documents: Vec<FrontendPreferenceDocument>,
    spaces: Vec<FrontendSpacePreference>,
}
impl DesktopState {
    pub(crate) async fn prepare_desktop_account_export(
        &self,
        input: AccountExportInput,
    ) -> Result<PreparedDesktopAccountExport, AccountExportCommandError> {
        input.validate_bounds()?;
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
            || input.account_id != encode_id(identity.account_id().as_bytes())
        {
            return Err(error("account_export_stale"));
        }
        Ok(PreparedDesktopAccountExport {
            binding,
            account_id: input.account_id,
            language: input.language,
            theme: input.theme,
            documents: input.documents,
            spaces: input.spaces,
        })
    }
    /// Seals the account backup under the unlocked root and keeps it as the newest copy handed
    /// to backup buddies; with a destination it is also saved there. `None` means no file.
    pub(crate) async fn save_desktop_account_export(
        &self,
        prepared: PreparedDesktopAccountExport,
        destination: Option<&Path>,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<Option<hub_app::AccountStateExportSaveOutcome>, AccountExportCommandError> {
        if destination.is_none() && !self.backup_friends_enabled() {
            return Err(error("backup_setting_unavailable"));
        }
        // Revalidate the captured account/session after the dialog and before any
        // root unlock. Platform prompt/password KDF runs with operations released.
        let identity = {
            let _operation = self.operations.write().await;
            self.require_app_unlocked()
                .map_err(|_| error("account_export_waiting_unlock"))?;
            if !self.device_unlock_binding_is_current(&prepared.binding) {
                return Err(error("account_export_stale"));
            }
            let identity = self
                .app
                .store()
                .local_identity()
                .map_err(|_| error("account_export_stale"))?
                .ok_or_else(|| error("account_export_stale"))?;
            if prepared.account_id != encode_id(identity.account_id().as_bytes()) {
                return Err(error("account_export_stale"));
            }
            identity
        };
        let admitted_destination = destination
            .map(|destination| {
                hub_store::admit_account_export_destination(
                    self.app.store().data_dir(),
                    destination,
                )
            })
            .transpose()
            .map_err(|error| {
                map_export_error(hub_app::AccountStateExportError::Destination(error))
            })?;
        let destination = admitted_destination
            .as_ref()
            .map(|admitted| admitted.path());
        let root = self.unlock_backup_root(identity, password).await?;
        let result = async {
            let (preferences, space_names_missing) = {
                let _operation = self.operations.write().await;
                self.require_app_unlocked()
                    .map_err(|_| error("account_export_waiting_unlock"))?;
                if !self.device_unlock_binding_is_current(&prepared.binding)
                    || self
                        .app
                        .store()
                        .local_identity()
                        .map_err(|_| error("account_export_stale"))?
                        != Some(identity)
                {
                    return Err(error("account_export_stale"));
                }
                let mirrors = self
                    .mirror_spaces
                    .export_rooms()
                    .map_err(|_| error("account_export_preferences_unavailable"))?;
                let mut spaces = BTreeMap::new();
                for space in prepared.spaces {
                    if space.notification > 3 {
                        return Err(error("account_export_preferences_invalid"));
                    }
                    let room = super::scoped_spaces::parse_scoped_room_id(&space.space_id)
                        .map_err(|_| error("account_export_preferences_invalid"))?;
                    if spaces
                        .insert(
                            room,
                            ExportSpacePreference {
                                room_id: room,
                                notification: space.notification,
                                mirror: mirrors.contains(&room),
                            },
                        )
                        .is_some()
                    {
                        return Err(error("account_export_preferences_invalid"));
                    }
                }
                for room in mirrors {
                    spaces.entry(room).or_insert(ExportSpacePreference {
                        room_id: room,
                        notification: 0,
                        mirror: true,
                    });
                }
                let mut documents = BTreeMap::new();
                for document in prepared.documents {
                    if document.key.len() > 64 || document.value.len() > 512 * 1024 {
                        return Err(error("account_export_preferences_invalid"));
                    }
                    if !matches!(
                        document.key.as_str(),
                        "appearance"
                            | "notifications"
                            | "notification-levels"
                            | "interface-sounds"
                            | "idle-lock"
                            | "link-policy"
                            | "voice-shortcut"
                            | "go-live"
                            | "ui-layout"
                    ) || documents.contains_key(&document.key)
                    {
                        return Err(error("account_export_preferences_invalid"));
                    }
                    let _: serde_json::Value = serde_json::from_str(&document.value)
                        .map_err(|_| error("account_export_preferences_invalid"))?;
                    documents.insert(document.key, document.value);
                }
                // Every implemented frontend preference store must have an explicit capture;
                // absence is not treated as an empty/default preference document.
                for required in [
                    "appearance",
                    "notifications",
                    "notification-levels",
                    "interface-sounds",
                    "idle-lock",
                    "link-policy",
                ] {
                    if !documents.contains_key(required) {
                        return Err(error("account_export_preferences_unavailable"));
                    }
                }
                let native_presence = serde_json::to_string(&self.presence_settings())
                    .map_err(|_| error("account_export_preferences_unavailable"))?;
                documents.insert("presence-settings".to_owned(), native_presence);
                // 0.0.1 test #75: every Space's name, so a restored device names the Spaces it
                // still fetches. A missing projection costs one optional document.
                let space_names = self
                    .app
                    .scoped_rooms()
                    .list_spaces()
                    .ok()
                    .and_then(|spaces| {
                        let listed = spaces
                            .into_iter()
                            .filter(|space| space.is_member)
                            .map(|space| (space.room_id, space.name.as_str().to_owned()));
                        serde_json::to_string(&self.syncing_spaces.names_for_backup(listed)).ok()
                    });
                let space_names_missing = space_names.is_none();
                if let Some(names) = space_names {
                    documents.insert("space-names".to_owned(), names);
                }
                // Only explicit settings files, not applied route/cache files or user data.
                for (key, file_name) in EXPORTED_NATIVE_SETTINGS_FILES {
                    use std::io::Read as _;
                    let value =
                        match std::fs::File::open(self.app.store().data_dir().join(file_name)) {
                            Ok(file) => {
                                let mut bytes = Vec::new();
                                file.take(512 * 1024 + 1)
                                    .read_to_end(&mut bytes)
                                    .map_err(|_| error("account_export_preferences_unavailable"))?;
                                if bytes.len() > 512 * 1024 {
                                    return Err(error("account_export_preferences_invalid"));
                                }
                                let value: serde_json::Value = serde_json::from_slice(&bytes)
                                    .map_err(|_| error("account_export_preferences_unavailable"))?;
                                serde_json::to_string(&value)
                                    .map_err(|_| error("account_export_preferences_unavailable"))?
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "null".to_owned(),
                            Err(_) => return Err(error("account_export_preferences_unavailable")),
                        };
                    documents.insert(key.to_owned(), value);
                }
                let policy = self
                    .app
                    .store()
                    .content_resource_policy()
                    .get()
                    .map_err(|_| error("account_export_preferences_unavailable"))?
                    .policy;
                documents.insert(
                    "content-contribution".to_owned(),
                    serde_json::to_string(&super::content::ContentContributionDocument::from(
                        policy,
                    ))
                    .map_err(|_| error("account_export_preferences_unavailable"))?,
                );

                (
                    ExportPreferences {
                        language: BoundedString::new(prepared.language)
                            .map_err(|_| error("account_export_preferences_invalid"))?,
                        theme: BoundedString::new(prepared.theme)
                            .map_err(|_| error("account_export_preferences_invalid"))?,
                        requests_with_code: Some(self.friend_request_sources().with_code),
                        requests_from_spaces: Some(self.friend_request_sources().from_spaces),
                        protect_trusted_friends: Some(self.backup_friends_enabled()),
                        // No persistent nickname feature exists in this source baseline.
                        nicknames: BoundedVec::new(Vec::new()).unwrap(),
                        spaces: BoundedVec::new(spaces.into_values().collect())
                            .map_err(|_| error("account_export_preferences_invalid"))?,
                        desktop_documents: BoundedVec::new(
                            documents
                                .into_iter()
                                .map(|(key, value)| {
                                    Ok(ExportPreferenceDocument {
                                        key: BoundedString::new(key).map_err(|_| {
                                            error("account_export_preferences_invalid")
                                        })?,
                                        value: BoundedString::new(value).map_err(|_| {
                                            error("account_export_preferences_invalid")
                                        })?,
                                    })
                                })
                                .collect::<Result<Vec<_>, AccountExportCommandError>>()?,
                        )
                        .map_err(|_| error("account_export_preferences_invalid"))?,
                        ext: OpaqueExtensions::default(),
                    },
                    space_names_missing,
                )
            };
            #[cfg(test)]
            super::enter_network_operation_gate(&self.account_export_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            // A file carries the DM history too (decision 2026-12-05); the device key
            // opens the rows it holds. A buddy-only backup is the state part alone.
            let device = match destination {
                Some(_) => Some(
                    self.app
                        .unlock_local_device_platform_user()
                        .await
                        .map_err(|_| error("account_export_waiting_unlock"))?,
                ),
                None => None,
            };
            // Source rebuild, encryption, staging and sync run without operations.
            let staged = hub_app::run_store_work(|| {
                let pending = self
                    .app
                    .export_desktop_backup(
                        &root,
                        device.as_ref().map(|device| device.signing_device()),
                        preferences,
                        space_names_missing,
                        &mut OsEntropy,
                    )
                    .map_err(map_export_error)?;
                match destination {
                    Some(destination) => {
                        // The Android document provider owns the final write. Until it can
                        // enforce an unused destination, a partial copy stays local.
                        #[cfg(target_os = "android")]
                        if pending.is_partial() {
                            return Err(error("account_export_incomplete"));
                        }
                        if !pending.is_partial() {
                            let _ = self
                                .app
                                .keep_own_backup_for_buddies(pending.bytes(), now_ms());
                        }
                        pending
                            .stage(&self.app, destination)
                            .map(Some)
                            .map_err(map_export_error)
                    }
                    None if !pending.holds_all_known() => Err(error("account_export_incomplete")),
                    None => self
                        .app
                        .keep_own_backup_for_buddies(pending.bytes(), now_ms())
                        .map(|_| None)
                        .map_err(|err| match err {
                            hub_app::BackupBuddyError::Disabled => {
                                error("backup_setting_unavailable")
                            }
                            _ => error("account_export_write_failed"),
                        }),
                }
            });
            if let Some(device) = device {
                device.lock();
            }
            let staged = staged?;
            let Some(staged) = staged else {
                return Ok(None);
            };
            #[cfg(test)]
            super::enter_network_operation_gate(&self.account_export_gates, |gates| {
                gates.before_commit.clone()
            })
            .await;
            let _operation = self.operations.write().await;
            self.require_app_unlocked()
                .map_err(|_| error("account_export_waiting_unlock"))?;
            if !self.device_unlock_binding_is_current(&prepared.binding) {
                return Err(error("account_export_stale"));
            }
            // Native session/app lock is held only across the final short Store
            // identity/frontier/evidence/floor guard and filesystem promotion.
            let outcome =
                hub_app::run_store_work(|| staged.promote(&self.app).map_err(map_export_error))?;
            // The legacy command collapses all non-Saved outcomes to durable=false.
            // Its structured code channel preserves both distinct partial receipts.
            match outcome {
                hub_app::AccountStateExportSaveOutcome::PartialSaved { durable } => {
                    Err(error(if durable {
                        "account_export_partial_saved"
                    } else {
                        "account_export_partial_unconfirmed"
                    }))
                }
                complete => Ok(Some(complete)),
            }
        }
        .await;
        root.lock();
        result
    }
}
impl DesktopState {
    /// Unlocks `identity`'s root with `password`, or through the platform user without one.
    /// An app password seals only the device vault when the root stays with the platform
    /// user (every account made on this device): there `password` is checked against the
    /// app password and the root then opens through the platform user.
    /// The password KDF and the platform prompt run with operations released.
    pub(super) async fn unlock_backup_root(
        &self,
        identity: hub_store::LocalIdentity,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<hub_crypto::RootVaultSession, AccountExportCommandError> {
        let Some(password) = password else {
            return self.unlock_backup_root_platform_user().await;
        };
        if password.is_empty() || password.len() > 1024 {
            return Err(error("account_export_waiting_unlock"));
        }
        let password = VaultPassword::new(password.as_str());
        let now = now_ms();
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let protector = hub_app::run_store_work(|| self.app.store().vault().load(key))
            .map_err(|err| map_vault_unlock_error(hub_store::VaultAccessError::Store(err)))?
            .protector_kind();
        if matches!(protector, hub_crypto::VaultProtectorKind::PasswordArgon2id) {
            return hub_app::run_store_work(|| {
                self.app
                    .store()
                    .vault()
                    .unlock_root_password(key, &password, now)
            })
            .map_err(map_vault_unlock_error);
        }
        self.app
            .confirm_app_password(password, now)
            .await
            .map_err(|err| match err {
                hub_app::AppPasswordError::Wrong { .. }
                | hub_app::AppPasswordError::Throttled { .. } => {
                    error("account_export_waiting_unlock")
                }
                _ => error("account_export_unlock_unavailable"),
            })?;
        self.unlock_backup_root_platform_user().await
    }

    async fn unlock_backup_root_platform_user(
        &self,
    ) -> Result<hub_crypto::RootVaultSession, AccountExportCommandError> {
        self.app
            .unlock_local_root_platform_user()
            .await
            .map_err(|err| match err {
                hub_app::LocalRootUnlockError::Vault(err) => map_vault_unlock_error(err),
                hub_app::LocalRootUnlockError::RootIdentityMismatch => {
                    error("account_export_stale")
                }
                // A root sealed with the app password opens only with it: the caller asks for
                // it, as for a wrong one. Not "needs admin access" (`root_unavailable`).
                hub_app::LocalRootUnlockError::AppPasswordRequired => {
                    error("account_export_waiting_unlock")
                }
                _ => error("account_export_root_unavailable"),
            })
    }
}
fn map_vault_unlock_error(err: hub_store::VaultAccessError) -> AccountExportCommandError {
    match err {
        hub_store::VaultAccessError::Store(hub_store::StoreError::VaultNotFound) => {
            error("account_export_root_unavailable")
        }
        hub_store::VaultAccessError::Vault(
            hub_crypto::VaultError::UnlockFailed | hub_crypto::VaultError::UnlockThrottled { .. },
        ) => error("account_export_waiting_unlock"),
        _ => error("account_export_unlock_unavailable"),
    }
}
fn map_export_error(error_value: hub_app::AccountStateExportError) -> AccountExportCommandError {
    use hub_app::AccountStateExportError as E;
    error(match error_value {
        E::Destination(hub_store::AccountExportDestinationError::Protected) => {
            "account_export_protected_path"
        }
        E::Destination(hub_store::AccountExportDestinationError::Changed) => "account_export_stale",
        E::WaitingForUnlock => "account_export_waiting_unlock",
        E::TooLarge => "account_export_too_large",
        E::Stale | E::Version(hub_store::OwnAccountBackupVersionError::StaleSnapshot) => {
            "account_export_stale"
        }
        E::Authority => "account_export_authority",
        E::Incomplete => "account_export_incomplete",
        E::Snapshot => "account_export_preferences_invalid",
        _ => "account_export_write_failed",
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    fn input(account_id: String) -> AccountExportInput {
        AccountExportInput {
            account_id,
            language: "tr".to_owned(),
            theme: "system".to_owned(),
            documents: Vec::new(),
            spaces: Vec::new(),
        }
    }
    #[tokio::test]
    async fn stale_desktop_binding_after_dialog_preserves_prior_file_and_counter() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let prepared = state
            .prepare_desktop_account_export(input(encode_id(identity.account_id().as_bytes())))
            .await
            .unwrap();
        let before = state
            .app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        let destination = dir.path().join("prior.yabk");
        std::fs::write(&destination, b"prior-valid-copy").unwrap();
        state.shutting_down.store(true, Ordering::Release);
        let error_value = state
            .save_desktop_account_export(prepared, Some(&destination), None)
            .await
            .unwrap_err();
        assert_eq!(error_value.code, "account_export_stale");
        assert_eq!(std::fs::read(&destination).unwrap(), b"prior-valid-copy");
        assert_eq!(
            state
                .app
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            before
        );
    }
    #[tokio::test]
    async fn missing_frontend_preference_capture_never_silently_exports_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let prepared = state
            .prepare_desktop_account_export(input(encode_id(identity.account_id().as_bytes())))
            .await
            .unwrap();
        let before = state
            .app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let destination = export_dir.path().join("prior.yabk");
        std::fs::write(&destination, b"prior-valid-copy").unwrap();
        assert_eq!(
            state
                .save_desktop_account_export(prepared, Some(&destination), None)
                .await
                .unwrap_err()
                .code,
            "account_export_preferences_unavailable"
        );
        assert_eq!(std::fs::read(&destination).unwrap(), b"prior-valid-copy");
        assert_eq!(
            state
                .app
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            before
        );
    }

    fn captured_input(account_id: String) -> AccountExportInput {
        let documents = [
            "appearance",
            "notifications",
            "notification-levels",
            "interface-sounds",
            "idle-lock",
            "link-policy",
        ]
        .into_iter()
        .map(|key| FrontendPreferenceDocument {
            key: key.to_owned(),
            value: "{}".to_owned(),
        })
        .collect();
        AccountExportInput {
            account_id,
            language: "tr".to_owned(),
            theme: "system".to_owned(),
            documents,
            spaces: Vec::new(),
        }
    }
    #[tokio::test]
    async fn export_003_pending_friend_without_signed_records_preserves_complete_copies() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let input = || captured_input(encode_id(owner.as_bytes()));
        let destination = out.path().join("backup.yabk");
        let prepared = state.prepare_desktop_account_export(input()).await.unwrap();
        state
            .save_desktop_account_export(prepared, Some(&destination), None)
            .await
            .unwrap();
        let held = || {
            state
                .app
                .store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .unwrap()
                .1
        };
        let before = (held(), std::fs::read(&destination).unwrap());
        let versions = state.app.store().own_account_backup_versions();
        let advertised = versions.state(owner).unwrap().newest_known();
        state
            .app
            .store()
            .put_pending_backup_friend(
                owner,
                &hub_store::PendingBackupFriend {
                    contact: hub_core::account_state_export::ExportContact {
                        peer_account: hub_core::ids::AccountId::from_bytes([9; 32]),
                        state: hub_core::wire::ContactState::ACCEPTED,
                        request_id: None,
                    },
                    requests: Default::default(),
                    retry_at_ms: 0,
                },
            )
            .unwrap();
        let prepared = state.prepare_desktop_account_export(input()).await.unwrap();
        let error = state
            .save_desktop_account_export(prepared, Some(&destination), None)
            .await
            .unwrap_err();
        assert_eq!(error.code, "account_export_incomplete");
        assert_eq!((held(), std::fs::read(&destination).unwrap()), before);
        let partial = out.path().join("partial.yabk");
        let prepared = state.prepare_desktop_account_export(input()).await.unwrap();
        let result = state
            .save_desktop_account_export(prepared, Some(&partial), None)
            .await;
        assert!(
            partial.is_file(),
            "a silent restored friend must not block explicit saves"
        );
        assert_eq!(result.unwrap_err().code, "account_export_partial_saved");
        assert_eq!((held(), std::fs::read(destination).unwrap()), before);
        assert_eq!(versions.state(owner).unwrap().newest_known(), advertised);
    }

    /// A restored friend who never answers again leaves one contact without signed
    /// records for good. This device's backup must still reach the friends that keep it: before
    /// the restore they hold only the lost device's copy, and nothing made since is in it.
    #[tokio::test]
    async fn a_friend_who_stays_silent_after_a_restore_does_not_end_backups_to_friends() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        state
            .app
            .store()
            .put_pending_backup_friend(
                owner,
                &hub_store::PendingBackupFriend {
                    contact: hub_core::account_state_export::ExportContact {
                        peer_account: hub_core::ids::AccountId::from_bytes([9; 32]),
                        state: hub_core::wire::ContactState::ACCEPTED,
                        request_id: None,
                    },
                    requests: Default::default(),
                    retry_at_ms: 0,
                },
            )
            .unwrap();
        let prepared = state
            .prepare_desktop_account_export(captured_input(encode_id(owner.as_bytes())))
            .await
            .unwrap();
        // The call background production makes: no file, the copy for trusted friends.
        let saved = state
            .save_desktop_account_export(prepared, None, None)
            .await;
        assert!(
            saved.is_ok(),
            "one silent friend refused the backup for every trusted friend: {:?}",
            saved.err()
        );
        assert!(
            state
                .app
                .store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .is_some(),
            "no copy waits for the trusted friends"
        );
    }

    #[tokio::test]
    async fn off_003_file_export_does_not_create_a_buddy_copy() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        state.set_backup_friends_enabled(false).await.unwrap();
        let prepared = state
            .prepare_desktop_account_export(captured_input(encode_id(owner.as_bytes())))
            .await
            .unwrap();
        let path = out.path().join("local.yabk");
        state
            .save_desktop_account_export(prepared, Some(&path), None)
            .await
            .unwrap();
        assert!(path.is_file());
        assert!(
            state
                .app
                .store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn account_queries_progress_while_export_preparation_is_off_operations() {
        use std::{sync::Arc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(dir.path())).unwrap());
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let prepared = state
            .prepare_desktop_account_export(captured_input(encode_id(
                identity.account_id().as_bytes(),
            )))
            .await
            .unwrap();
        let gate = super::super::NetworkOperationTestGate::default();
        state.account_export_gates.lock().await.before_network = Some(gate.clone());
        let worker = Arc::clone(&state);
        let destination = export_dir.path().join("backup.yabk");
        let export = tokio::spawn(async move {
            worker
                .save_desktop_account_export(prepared, Some(&destination), None)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.wait_until_entered())
            .await
            .unwrap();
        let query = tokio::time::timeout(Duration::from_secs(2), state.operations.write())
            .await
            .expect("queries must not wait behind preparation/staging");
        assert_eq!(state.app.store().local_identity().unwrap(), Some(identity));
        drop(query);
        assert!(!export.is_finished());
        gate.release();
        tokio::time::timeout(Duration::from_secs(10), export)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
    #[tokio::test]
    async fn native_scope_invalidated_after_full_file_staging_never_promotes() {
        use std::{sync::Arc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(dir.path())).unwrap());
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let prepared = state
            .prepare_desktop_account_export(captured_input(encode_id(
                identity.account_id().as_bytes(),
            )))
            .await
            .unwrap();
        let gate = super::super::NetworkOperationTestGate::default();
        state.account_export_gates.lock().await.before_commit = Some(gate.clone());
        let destination = export_dir.path().join("backup.yabk");
        std::fs::write(&destination, b"previous-valid-copy").unwrap();
        let worker = Arc::clone(&state);
        let target = destination.clone();
        let export = tokio::spawn(async move {
            worker
                .save_desktop_account_export(prepared, Some(&target), None)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.wait_until_entered())
            .await
            .unwrap();
        let operation = tokio::time::timeout(Duration::from_secs(2), state.operations.write())
            .await
            .unwrap();
        state.shutting_down.store(true, Ordering::Release);
        drop(operation);
        gate.release();
        let result = tokio::time::timeout(Duration::from_secs(10), export)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err().code, "account_export_stale");
        let held = state
            .app
            .store()
            .backup_buddies()
            .held_file(identity.account_id())
            .unwrap()
            .expect("file failure after staging must keep the local hold");
        hub_crypto::account_backup::verify_account_backup(&held.1, identity.account_id()).unwrap();
        assert_eq!(std::fs::read(destination).unwrap(), b"previous-valid-copy");
        assert_eq!(state.app.store().local_identity().unwrap(), Some(identity));
    }
    /// A password-sealed account (yappers-server, headless) exports with its app password; once
    /// the unlock's hold on the root ended, an export without it waits for the password (the
    /// dialog asks) instead of claiming the device lacks admin access (swarm 2026-12-05).
    #[tokio::test]
    async fn password_sealed_account_exports_with_its_app_password() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = tempfile::tempdir().unwrap();
        let password = || Some(zeroize::Zeroizing::new("sealed-export-password".to_owned()));
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state
            .create_account_with_password(Some("sealed-export-password".to_owned()))
            .await
            .unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let input = || captured_input(encode_id(identity.account_id().as_bytes()));
        drop(state);
        // After a restart the account opens locked; the password typed at the lock screen opens
        // it, and the unlock's hold on the root ends with its mailbox pass.
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state
            .app_unlock("sealed-export-password".to_owned())
            .await
            .unwrap();
        state.app.release_unlock_root();
        let destination = export_dir.path().join("backup.yabk");
        let prepared = state.prepare_desktop_account_export(input()).await.unwrap();
        assert_eq!(
            state
                .save_desktop_account_export(prepared, Some(&destination), None)
                .await
                .unwrap_err()
                .code,
            "account_export_waiting_unlock"
        );
        let prepared = state.prepare_desktop_account_export(input()).await.unwrap();
        let saved = state
            .save_desktop_account_export(prepared, Some(&destination), password())
            .await;
        assert!(saved.is_ok(), "{:?}", saved.err().map(|e| e.code));
        assert!(std::fs::metadata(&destination).unwrap().len() > 0);
    }
}
