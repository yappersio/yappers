use hub_app::{DeviceManagementError, LocalRootImportError, LocalRootUnlockError};
use hub_core::ids::DeviceId;
use hub_crypto::{CryptoError, RootVaultSession};
use hub_store::{StoreError, VaultAccessError};
use serde::Serialize;
use zeroize::Zeroizing;

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{
    AppSnapshot, DesktopState, DesktopStateError, DeviceRemoval, MAX_SEED_INPUT_BYTES,
    StartupAccount, encode_id, map_platform_vault_error,
};

/// How long removing devices waits for friends' re-sync acceptances before it removes anyway.
const REMOVAL_FRIEND_RESYNC_WAIT: std::time::Duration = std::time::Duration::from_secs(45);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRevokeResponse {
    revision: u64,
    snapshot: Option<AppSnapshot>,
    device_id: String,
    device_generation: u32,
    manifest_id: String,
    frozen_seq: u64,
    view_refresh_degraded: bool,
    network_refresh_failed: bool,
    snapshot_refresh_failed: bool,
}

/// #34: the restore step's "Remove selected".
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicesRemoveResponse {
    revision: u64,
    snapshot: Option<AppSnapshot>,
    /// Removals signed and durable here when the call returned.
    removed: usize,
    /// #180: removals still running in the background (friends re-sync before they are
    /// signed); the device list shows each one's `removal` state.
    pending: usize,
    /// A removal failed; the ones before it stand.
    incomplete: bool,
}

/// #180: what [`DesktopState::remove_devices`] leaves to [`DesktopState::finish_device_removal`].
pub struct DeviceRemovalFollowUp {
    context: super::NetworkOperationContext,
    targets: Vec<(String, u32)>,
    parsed: Vec<(DeviceId, u32)>,
    /// The friends to re-sync before the removal is signed, with the root the person unlocked
    /// for it; `None` once it is signed.
    resync: Option<(Vec<hub_core::ids::AccountId>, HeldRoot)>,
}

#[cfg(all(test, windows))]
impl DeviceRemovalFollowUp {
    /// Whether this follow-up holds an unlocked root, and the flag its lock sets.
    pub(super) fn held_root(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.resync
            .as_ref()
            .filter(|(_, root)| root.root.is_some())
            .map(|(_, root)| std::sync::Arc::clone(&root.locked))
    }
}

/// #180: the root the person unlocked when they removed devices, held for a background removal
/// that must wait for friends' re-syncs first, so no keychain prompt appears later out of
/// nowhere. It stays unlocked at most the re-sync wait ([`REMOVAL_FRIEND_RESYNC_WAIT`], 45 s)
/// plus the signing, inside the root session's own revoke limit, and is locked on every exit:
/// once it signs, and on a stale network generation, an error, a cancelled task or a follow-up
/// dropped without running.
pub(super) struct HeldRoot {
    root: Option<RootVaultSession>,
    #[cfg(test)]
    locked: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl HeldRoot {
    fn new(root: RootVaultSession) -> Self {
        Self {
            root: Some(root),
            #[cfg(test)]
            locked: std::sync::Arc::default(),
        }
    }

    /// Hands the root to the signing, which locks it.
    fn take(&mut self) -> Option<RootVaultSession> {
        let root = self.root.take();
        #[cfg(test)]
        self.locked.store(true, Ordering::Release);
        root
    }
}

impl Drop for HeldRoot {
    fn drop(&mut self) {
        if let Some(root) = self.take() {
            root.lock();
        }
    }
}

impl DevicesRemoveResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

impl DeviceRevokeResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

impl DesktopState {
    /// The machine's default device name (its host name, else its platform), used to prefill
    /// "Name this device".
    pub fn default_local_device_name(&self) -> String {
        super::device_book::local_label().0
    }

    /// Renames this device and publishes the declaration at once; blank resets to the machine's
    /// default name and forgets the explicit override. Returns the refreshed snapshot.
    pub async fn rename_local_device(&self, name: String) -> Result<AppSnapshot, DesktopStateError> {
        let (default_name, platform) = super::device_book::local_label();
        let trimmed = name.trim();
        let reset = trimmed.is_empty();
        let chosen = if reset {
            default_name
        } else {
            trimmed.to_owned()
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::DeviceUnlock);
        }
        let identity = self.app.store().local_identity().ok().flatten();
        let previous_override = identity.as_ref().and_then(|identity| {
            let device_id = encode_id(identity.device_id().as_bytes());
            self.local_device_labels
                .name(&device_id, identity.device_generation())
        });
        let persisted = identity.as_ref().map_or(Ok(()), |identity| {
            let device_id = encode_id(identity.device_id().as_bytes());
            if reset {
                self.local_device_labels
                    .forget(&device_id, identity.device_generation())
            } else {
                self.local_device_labels.remember(
                    &device_id,
                    identity.device_generation(),
                    &chosen,
                )
            }
        });
        if persisted.is_err() {
            device.lock();
            return Err(DesktopStateError::StateUnavailable);
        }
        let result = if reset {
            self.app.reset_local_device_label(
                device.signing_device(),
                &chosen,
                platform,
                super::now_ms(),
            )
        } else {
            self.app.rename_local_device(
                device.signing_device(),
                &chosen,
                platform,
                super::now_ms(),
            )
        };
        if result.is_err()
            && let Some(identity) = identity.as_ref()
        {
            let device_id = encode_id(identity.device_id().as_bytes());
            match previous_override {
                Some(name) => {
                    let _ = self.local_device_labels.remember(
                        &device_id,
                        identity.device_generation(),
                        &name,
                    );
                }
                None => {
                    let _ = self
                        .local_device_labels
                        .forget(&device_id, identity.device_generation());
                }
            }
        }
        device.lock();
        result.map_err(|_| DesktopStateError::StateUnavailable)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.snapshot_for(account, revision)
    }
}

impl DesktopState {
    pub async fn enable_device_admin(
        &self,
        words: String,
        root_password: Option<String>,
    ) -> Result<AppSnapshot, DesktopStateError> {
        if words.len() > MAX_SEED_INPUT_BYTES {
            return Err(DesktopStateError::SeedInputTooLong);
        }
        let words = Zeroizing::new(words);
        let root_password = root_password
            .map(super::app_lock::app_password_input)
            .transpose()?;
        // Binding captured under a short `self.operations` acquisition, released
        // before the root import - a platform prompt on Linux/macOS that can
        // block indefinitely - runs with no lock held. See
        // `DesktopState::unlock_device_outside_operations` for the same pattern
        // applied to the device (rather than root) vault.
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        match self
            .app
            .import_local_root_platform_user(
                words.as_str(),
                root_password.as_ref(),
                super::now_ms(),
            )
            .await
        {
            Ok(()) | Err(LocalRootImportError::RootAlreadyAvailable) => {}
            Err(LocalRootImportError::Crypto(
                CryptoError::InvalidMnemonic | CryptoError::UnsupportedMnemonicWordCount { .. },
            )) => return Err(DesktopStateError::InvalidSeedPhrase),
            Err(LocalRootImportError::AccountMismatch) => {
                return Err(DesktopStateError::RootSeedMismatch);
            }
            Err(LocalRootImportError::Vault(error)) => {
                return Err(
                    map_platform_vault_error(error).unwrap_or(DesktopStateError::DeviceAdminImport)
                );
            }
            Err(LocalRootImportError::AppPasswordRequired) => {
                return Err(DesktopStateError::AppLock(
                    super::AppLockErrorKind::CurrentRequired,
                ));
            }
            Err(LocalRootImportError::AppPassword(error)) => {
                return Err(super::app_lock::map_app_password_error(error));
            }
            Err(_) => return Err(DesktopStateError::DeviceAdminImport),
        }
        let _operation = self.operations.write().await;
        if !self.device_unlock_binding_is_current(&binding) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let account = self.ready_account()?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(account, revision)
    }

    /// Revokes a device. Root unlock (a platform prompt) and the network
    /// refresh both run without holding `self.operations`, so other
    /// commands - including queries - are never blocked behind them.
    ///
    /// `prepare_revoke` still runs before the unlock, under the same short
    /// `self.operations` acquisition used to capture the network operation
    /// context: it is a pure local validation (no platform prompt, no
    /// network access), and running it first preserves the existing
    /// fail-fast contract for a doomed revoke (the running local device, an
    /// unknown/inactive device generation) without ever unlocking the root
    /// vault for it.
    pub async fn revoke_device(
        &self,
        device_id: String,
        device_generation: u32,
        root_password: Option<String>,
    ) -> Result<DeviceRevokeResponse, DesktopStateError> {
        let device_id = parse_device_id(&device_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::DeviceAdminUnavailable)
            .await?;
        let prepared = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::DeviceAdminUnavailable);
            }
            self.app
                .devices()
                .prepare_revoke(device_id, device_generation)
                .map_err(map_prepare_error)?
        };
        let root = match root_password
            .map(super::app_lock::app_password_input)
            .transpose()?
        {
            Some(password) => {
                self.app
                    .unlock_local_root_with_password(password, super::now_ms())
                    .await
            }
            None => self.app.unlock_local_root_platform_user().await,
        }
        .map_err(map_root_unlock_error)?;

        let (report, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                root.lock();
                return Err(DesktopStateError::DeviceAdminUnavailable);
            }
            let report = self
                .app
                .devices()
                .commit_revoke(root, prepared)
                .map_err(map_commit_error)?;
            *self
                .friend_invite
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)? = None;
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (report, mutation_revision)
        };

        #[cfg(test)]
        enter_network_operation_gate(&self.device_revoke_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let refresh_revision = self
            .refresh_network_after_mutation_for_generation(context.network_generation)
            .await;
        #[cfg(test)]
        enter_network_operation_gate(&self.device_revoke_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let revision = refresh_revision.unwrap_or(mutation_revision);
        let network_refresh_failed =
            matches!(self.network_condition().status, super::NetworkStatus::Error);
        let snapshot = self.snapshot_for(StartupAccount::Ready(context.identity), revision);
        let snapshot_refresh_failed = snapshot.is_err();
        Ok(DeviceRevokeResponse {
            revision,
            snapshot: snapshot.ok(),
            device_id: encode_id(report.device_id.as_bytes()),
            device_generation: report.device_generation,
            manifest_id: encode_id(report.manifest_id.as_bytes()),
            frozen_seq: report.frozen_seq,
            view_refresh_degraded: report.view_refresh_degraded,
            network_refresh_failed,
            snapshot_refresh_failed,
        })
    }
}

impl DesktopState {
    /// Revokes every one of `targets` under one root unlock (#34, the restore step).
    ///
    /// #180: the person never waits on the network. When no friendship rests only on a target,
    /// the signed removal is committed here and the call returns once it is durable; the
    /// network publication follows in the background
    /// ([`Self::finish_device_removal`]). When one does (a device restored from the recovery
    /// words), those friends must re-sync before the removal is signed, so its lane map covers
    /// the lanes they hold; the call then returns at once with the targets `pending`, and the
    /// re-sync, the signed removal and its publication run in the background. Either way each
    /// target's state reads in the device list (`removal`).
    pub async fn remove_devices(
        &self,
        targets: Vec<(String, u32)>,
        root_password: Option<String>,
    ) -> Result<(DevicesRemoveResponse, DeviceRemovalFollowUp), DesktopStateError> {
        if targets.is_empty() || targets.len() > hub_core::limits::ACTIVE_DEVICES {
            return Err(DesktopStateError::InvalidDeviceId);
        }
        let parsed = targets
            .iter()
            .map(|(device_id, generation)| parse_device_id(device_id).map(|id| (id, *generation)))
            .collect::<Result<Vec<_>, _>>()?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::DeviceAdminUnavailable)
            .await?;
        {
            // Fail fast, before any root unlock or background work: the local device, an
            // unknown or inactive generation.
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::DeviceAdminUnavailable);
            }
            for (device_id, generation) in &parsed {
                self.app
                    .devices()
                    .prepare_revoke(*device_id, *generation)
                    .map_err(map_prepare_error)?;
            }
        }
        let local = context.identity.account_id();
        let resync = self.removal_resync(local, &parsed);
        // The root opens now, while the person acts, on either path: never later in the
        // background, where a keychain prompt would come out of nowhere. A password-sealed
        // root uses the app password the UI already asked for.
        let root = match root_password
            .map(super::app_lock::app_password_input)
            .transpose()?
        {
            Some(password) => {
                self.app
                    .unlock_local_root_with_password(password, super::now_ms())
                    .await
            }
            None => self.app.unlock_local_root_platform_user().await,
        }
        .map_err(map_root_unlock_error)?;
        if resync.is_empty() {
            let (removed, incomplete, revision) =
                self.commit_device_removals(context, root, &parsed).await?;
            self.device_book
                .set_removal(&targets, Some(DeviceRemoval::Publishing));
            let _operation = self.operations.write().await;
            let snapshot = self
                .snapshot_for(StartupAccount::Ready(context.identity), revision)
                .ok();
            return Ok((
                DevicesRemoveResponse {
                    revision,
                    snapshot,
                    removed,
                    pending: 0,
                    incomplete,
                },
                DeviceRemovalFollowUp {
                    context,
                    targets,
                    parsed,
                    resync: None,
                },
            ));
        }
        let root = HeldRoot::new(root);
        self.device_book
            .set_removal(&targets, Some(DeviceRemoval::Removing));
        let _operation = self.operations.write().await;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let snapshot = self
            .snapshot_for(StartupAccount::Ready(context.identity), revision)
            .ok();
        Ok((
            DevicesRemoveResponse {
                revision,
                snapshot,
                removed: 0,
                pending: targets.len(),
                incomplete: false,
            },
            DeviceRemovalFollowUp {
                context,
                targets,
                parsed,
                resync: Some((resync, root)),
            },
        ))
    }

    /// The friendships to re-sync before `targets` go; a test may name them.
    fn removal_resync(
        &self,
        local: hub_core::ids::AccountId,
        targets: &[(DeviceId, u32)],
    ) -> Vec<hub_core::ids::AccountId> {
        #[cfg(test)]
        if let Some(resync) = self
            .removal_resync_override
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return resync;
        }
        hub_app::run_store_work(|| self.app.friends_to_resync_before_removal(local, targets))
    }

    /// #180: the part of [`Self::remove_devices`] the person does not wait for: the friends'
    /// re-sync and the signed removal when they were needed, then network publication.
    /// The device list shows each step (`removal`). Returns the revision of the last
    /// change, for the embedder to announce.
    pub async fn finish_device_removal(&self, follow_up: DeviceRemovalFollowUp) -> u64 {
        let DeviceRemovalFollowUp {
            context,
            targets,
            parsed,
            resync,
        } = follow_up;
        if let Some((resync, mut root)) = resync {
            // Bounded: the root waits here at most REMOVAL_FRIEND_RESYNC_WAIT (45 s).
            self.app
                .resync_friends_before_removal(
                    context.identity.account_id(),
                    &parsed,
                    resync,
                    REMOVAL_FRIEND_RESYNC_WAIT,
                )
                .await;
            let signed = match root.take() {
                Some(root) => self.commit_device_removals(context, root, &parsed).await,
                None => Err(DesktopStateError::DeviceAdminUnavailable),
            };
            match signed {
                // A removal that stopped part way leaves the ones before it standing.
                Ok((_, incomplete, _)) => self.device_book.set_removal(
                    &targets,
                    Some(if incomplete {
                        DeviceRemoval::Failed
                    } else {
                        DeviceRemoval::Publishing
                    }),
                ),
                Err(error) => {
                    tracing::warn!(?error, "devices: the background removal was not signed");
                    self.device_book
                        .set_removal(&targets, Some(DeviceRemoval::Failed));
                    return self.revision.fetch_add(1, Ordering::AcqRel) + 1;
                }
            }
        }
        self.refresh_network_after_mutation_for_generation(context.network_generation)
            .await;
        let published: Vec<_> = targets
            .into_iter()
            .filter(|(device_id, generation)| {
                self.device_book.removal(device_id, *generation) == Some(DeviceRemoval::Publishing)
            })
            .collect();
        self.device_book.set_removal(&published, None);
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Signs the removal of each of `targets` under `root`, which it locks: durable here when
    /// it returns. The removed count, whether a removal stopped part way, and the revision.
    async fn commit_device_removals(
        &self,
        context: super::NetworkOperationContext,
        root: RootVaultSession,
        targets: &[(DeviceId, u32)],
    ) -> Result<(usize, bool, u64), DesktopStateError> {
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            root.lock();
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let (reports, failure) = self.app.devices().revoke_many(root, targets);
        if let Some(error) = &failure {
            tracing::warn!(?error, removed = reports.len(), "device removal stopped");
        }
        if reports.is_empty() {
            return Err(failure.map_or(DesktopStateError::DeviceRevoke, map_prepare_error));
        }
        *self
            .friend_invite
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = None;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok((reports.len(), failure.is_some(), revision))
    }
}

pub(super) fn map_root_unlock_error(error: LocalRootUnlockError) -> DesktopStateError {
    match error {
        LocalRootUnlockError::AccountNotInitialized
        | LocalRootUnlockError::Vault(VaultAccessError::Store(StoreError::VaultNotFound)) => {
            DesktopStateError::DeviceAdminRequired
        }
        LocalRootUnlockError::Vault(VaultAccessError::Vault(error)) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::DeviceAdminUnavailable)
        }
        LocalRootUnlockError::Vault(VaultAccessError::Store(_)) => {
            DesktopStateError::DeviceAdminUnavailable
        }
        LocalRootUnlockError::AppPasswordRequired => {
            DesktopStateError::AppLock(super::AppLockErrorKind::CurrentRequired)
        }
        LocalRootUnlockError::AppPassword(error) => super::app_lock::map_app_password_error(error),
        LocalRootUnlockError::RootIdentityMismatch
        | LocalRootUnlockError::Store(_)
        | LocalRootUnlockError::Record(_)
        | LocalRootUnlockError::Activation(_) => DesktopStateError::DeviceAdminUnavailable,
    }
}

pub(super) fn parse_device_id(value: &str) -> Result<DeviceId, DesktopStateError> {
    if value.len() != 64 {
        return Err(DesktopStateError::InvalidDeviceId);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::InvalidDeviceId)?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::InvalidDeviceId)?;
    Ok(DeviceId::from_bytes(bytes))
}

fn map_prepare_error(error: DeviceManagementError) -> DesktopStateError {
    match error {
        DeviceManagementError::CannotRevokeLocalDevice => {
            DesktopStateError::CannotRevokeLocalDevice
        }
        DeviceManagementError::DeviceGenerationUnknown => {
            DesktopStateError::DeviceGenerationUnknown
        }
        DeviceManagementError::DeviceGenerationNotActive => {
            DesktopStateError::DeviceGenerationNotActive
        }
        _ => DesktopStateError::DeviceRevoke,
    }
}

fn map_commit_error(_: DeviceManagementError) -> DesktopStateError {
    DesktopStateError::DeviceRevoke
}
use std::sync::atomic::Ordering;
