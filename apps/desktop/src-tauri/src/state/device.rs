use hub_app::{DeviceManagementError, LocalRootImportError, LocalRootUnlockError};
use hub_core::ids::DeviceId;
use hub_crypto::CryptoError;
use hub_store::{StoreError, VaultAccessError};
use serde::Serialize;
use zeroize::Zeroizing;

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{
    AppSnapshot, DesktopState, DesktopStateError, MAX_SEED_INPUT_BYTES, StartupAccount, encode_id,
    map_platform_vault_error,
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
    removed: usize,
    /// A removal failed; the ones before it stand.
    incomplete: bool,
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
    pub async fn enable_device_admin(
        &self,
        words: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        if words.len() > MAX_SEED_INPUT_BYTES {
            return Err(DesktopStateError::SeedInputTooLong);
        }
        let words = Zeroizing::new(words);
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
            .import_local_root_platform_user(words.as_str())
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
            Err(_) => return Err(DesktopStateError::DeviceAdminImport),
        }
        let _operation = self.operations.lock().await;
        if !self.device_unlock_binding_is_current(&binding) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let account = self.ready_account()?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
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
    ) -> Result<DeviceRevokeResponse, DesktopStateError> {
        let device_id = parse_device_id(&device_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::DeviceAdminUnavailable)
            .await?;
        let prepared = {
            let _operation = self.operations.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::DeviceAdminUnavailable);
            }
            self.app
                .devices()
                .prepare_revoke(device_id, device_generation)
                .map_err(map_prepare_error)?
        };
        let root = self
            .app
            .unlock_local_root_platform_user()
            .await
            .map_err(map_root_unlock_error)?;

        let (report, mutation_revision) = {
            let _operation = self.operations.lock().await;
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
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let revision = refresh_revision.unwrap_or(mutation_revision);
        let network_refresh_failed =
            matches!(self.network_condition().status, super::NetworkStatus::Error);
        let snapshot = self.build_snapshot(StartupAccount::Ready(context.identity), revision);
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
    pub async fn remove_devices(
        &self,
        targets: Vec<(String, u32)>,
    ) -> Result<DevicesRemoveResponse, DesktopStateError> {
        if targets.is_empty() || targets.len() > hub_core::limits::ACTIVE_DEVICES {
            return Err(DesktopStateError::InvalidDeviceId);
        }
        let targets = targets
            .iter()
            .map(|(device_id, generation)| parse_device_id(device_id).map(|id| (id, *generation)))
            .collect::<Result<Vec<_>, _>>()?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::DeviceAdminUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::DeviceAdminUnavailable)
            .await?;
        // A friendship that rests only on a device about to go is re-synced first: the friend's
        // re-sync acceptance anchors it on this device, and its history brings the removed
        // devices' lanes the friend holds, so the removal's lane map covers them.
        self.app
            .resync_friends_before_removal(
                context.identity.account_id(),
                &targets,
                REMOVAL_FRIEND_RESYNC_WAIT,
            )
            .await;
        let root = self
            .app
            .unlock_local_root_platform_user()
            .await
            .map_err(map_root_unlock_error)?;
        let (removed, incomplete, mutation_revision) = {
            let _operation = self.operations.lock().await;
            if !self.network_operation_is_current(context) {
                root.lock();
                return Err(DesktopStateError::DeviceAdminUnavailable);
            }
            let (reports, failure) = self.app.devices().revoke_many(root, &targets);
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
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (reports.len(), failure.is_some(), mutation_revision)
        };
        let refresh_revision = self
            .refresh_network_after_mutation_for_generation(context.network_generation)
            .await;
        self.readopt_restored_backup().await;
        let _operation = self.operations.lock().await;
        let revision = refresh_revision.unwrap_or(mutation_revision);
        let snapshot = self
            .build_snapshot(StartupAccount::Ready(context.identity), revision)
            .ok();
        Ok(DevicesRemoveResponse {
            revision,
            snapshot,
            removed,
            incomplete,
        })
    }
}

impl DesktopState {
    /// The restore step removes the old devices before it finishes the backup install: a
    /// removed device's lane cutoffs that the backup could not rebuild while the device was
    /// still listed are restated now that no other device is (adoption is idempotent).
    async fn readopt_restored_backup(&self) {
        let Ok(Some(_)) = self.app.pending_account_backup_adoption() else {
            return;
        };
        let Ok(root) = self.app.unlock_local_root_platform_user().await else {
            tracing::info!(
                "restore: the backup was not adopted again after the device removal; the root did not open"
            );
            return;
        };
        let adopted = hub_app::run_store_work(|| self.app.readopt_begun_restore_backup(&root));
        root.lock();
        match adopted {
            Ok(true) => {
                tracing::info!("restore: adopted the backup again after removing the old devices");
            }
            Ok(false) => {}
            Err(error) => {
                tracing::info!(
                    ?error,
                    "restore: adopting the backup again after the device removal failed"
                );
            }
        }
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
        _ => DesktopStateError::DeviceAdminUnavailable,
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
