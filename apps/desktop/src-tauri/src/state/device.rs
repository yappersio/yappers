use hub_app::{DeviceManagementError, LocalRootImportError, LocalRootUnlockError};
use hub_core::ids::DeviceId;
use hub_crypto::CryptoError;
use hub_store::{StoreError, VaultAccessError};
use serde::Serialize;
use zeroize::Zeroizing;

use super::{
    AppSnapshot, DesktopState, DesktopStateError, MAX_SEED_INPUT_BYTES, encode_id,
    map_platform_vault_error,
};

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
        let _operation = self.operations.lock().await;
        let account = self.ready_account()?;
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
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
    }

    pub async fn revoke_device(
        &self,
        device_id: String,
        device_generation: u32,
    ) -> Result<DeviceRevokeResponse, DesktopStateError> {
        let device_id = parse_device_id(&device_id)?;
        let _operation = self.operations.lock().await;
        let account = self.ready_account()?;
        let prepared = self
            .app
            .devices()
            .prepare_revoke(device_id, device_generation)
            .map_err(map_prepare_error)?;
        let root = self
            .app
            .unlock_local_root_platform_user()
            .await
            .map_err(map_root_unlock_error)?;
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
        let refresh_revision = self.refresh_network_after_mutation().await;
        let revision = refresh_revision.unwrap_or(mutation_revision);
        let network_refresh_failed =
            matches!(self.network_condition().status, super::NetworkStatus::Error);
        let snapshot = self.build_snapshot(account, revision);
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

fn parse_device_id(value: &str) -> Result<DeviceId, DesktopStateError> {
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
