//! Host-side storage for mini apps (note 33, S2): the encrypted per-instance
//! row, the stable `selfAddr`, and the quota the bridge enforces. The row is
//! device-local and never synced; S3/S5 add the update stores around it.

use std::collections::BTreeMap;

use hub_core::ids::AccountId;
use hub_crypto::{
    MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES, OsEntropy, WebxdcAddressKey, WebxdcStorageKey,
};
use serde::{Deserialize, Serialize};

use super::{DesktopState, DesktopStateError};

/// The bytes one instance may keep in its `localStorage` map: keys and values.
pub(crate) const WEBXDC_STORAGE_QUOTA_BYTES: usize = 5 * 1024 * 1024;
const STORAGE_VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
struct StoredStorage {
    version: u8,
    local: BTreeMap<String, String>,
}

/// What opening a runner needs from the host: the bound account, the address
/// key for this instance's salt, the derived sealing key, the persisted map
/// and the stable `selfAddr`.
pub(crate) struct WebxdcPreparedStorage {
    pub(crate) account: AccountId,
    pub(crate) device_addr: String,
    pub(crate) address_key: WebxdcAddressKey,
    pub(crate) key: WebxdcStorageKey,
    pub(crate) local: BTreeMap<String, String>,
    pub(crate) self_addr: String,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum WebxdcHostError {
    #[error("the device key is unavailable")]
    DeviceUnavailable,
    #[error("the mini app instance changed while it opened")]
    Stale,
    #[error("mini app storage is unreadable")]
    Storage,
    #[error("mini app storage row is corrupt")]
    Corrupt,
}

impl DesktopState {
    /// Open the persisted storage for `instance` and derive its `selfAddr`.
    /// `salt` is the instance record's random 32 bytes, which S3 stores and
    /// every member holds; S2 receives it from the caller. The device is
    /// unlocked outside every lock, then revalidated under the read lock that
    /// serves the row.
    pub(crate) async fn webxdc_storage_open(
        &self,
        instance: &str,
        salt: &[u8; 32],
    ) -> Result<WebxdcPreparedStorage, WebxdcHostError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::Stale);
        }
        let account = device.identity().account_id();
        let device_id = device.identity().device_id();
        let address_key = WebxdcAddressKey::for_instance_salt(salt);
        let self_addr = address_key.account_addr(account);
        let device_addr = address_key.device_addr(device_id);
        let key = WebxdcStorageKey::for_device(device.signing_device());
        let row = self
            .app
            .store()
            .webxdc_storage()
            .load(account, instance)
            .map_err(|_| WebxdcHostError::Storage)?;
        drop(operation);
        device.lock();
        let local = match row {
            Some(sealed) => {
                let plaintext = key
                    .open(account, instance, &sealed)
                    .map_err(|_| WebxdcHostError::Corrupt)?;
                let stored: StoredStorage =
                    serde_json::from_slice(&plaintext).map_err(|_| WebxdcHostError::Corrupt)?;
                if stored.version != STORAGE_VERSION {
                    return Err(WebxdcHostError::Corrupt);
                }
                stored.local
            }
            None => BTreeMap::new(),
        };
        Ok(WebxdcPreparedStorage {
            account,
            device_addr,
            address_key,
            key,
            local,
            self_addr,
        })
    }

    /// Save `local` as `instance`'s row. The caller holds the derived key, so
    /// no device unlock is needed; the row stays bound to its account.
    pub(crate) fn webxdc_storage_save(
        &self,
        account: AccountId,
        instance: &str,
        key: &WebxdcStorageKey,
        local: &BTreeMap<String, String>,
    ) -> Result<(), WebxdcHostError> {
        if storage_bytes(local) > WEBXDC_STORAGE_QUOTA_BYTES {
            return Err(WebxdcHostError::Storage);
        }
        let plaintext = serde_json::to_vec(&StoredStorage {
            version: STORAGE_VERSION,
            local: local.clone(),
        })
        .map_err(|_| WebxdcHostError::Storage)?;
        if plaintext.len() > MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES {
            return Err(WebxdcHostError::Storage);
        }
        let sealed = key
            .seal(account, instance, &plaintext, &mut OsEntropy)
            .map_err(|_| WebxdcHostError::Storage)?;
        self.app
            .store()
            .webxdc_storage()
            .save(account, instance, &sealed)
            .map_err(|_| WebxdcHostError::Storage)
    }

    /// Remove every stored value the instance owns; used when the instance
    /// itself is deleted.
    pub(crate) fn webxdc_storage_forget(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Result<(), WebxdcHostError> {
        self.app
            .store()
            .webxdc_storage()
            .delete(account, instance)
            .map(|_| ())
            .map_err(|_| WebxdcHostError::Storage)
    }

    /// Read a saved row back for a test without unlocking the device.
    #[cfg(test)]
    pub(crate) fn webxdc_storage_local_for_test(
        &self,
        account: AccountId,
        instance: &str,
        key: &WebxdcStorageKey,
    ) -> Result<Option<BTreeMap<String, String>>, WebxdcHostError> {
        let Some(sealed) = self
            .app
            .store()
            .webxdc_storage()
            .load(account, instance)
            .map_err(|_| WebxdcHostError::Storage)?
        else {
            return Ok(None);
        };
        let plaintext = key
            .open(account, instance, &sealed)
            .map_err(|_| WebxdcHostError::Corrupt)?;
        let stored: StoredStorage =
            serde_json::from_slice(&plaintext).map_err(|_| WebxdcHostError::Corrupt)?;
        if stored.version != STORAGE_VERSION {
            return Err(WebxdcHostError::Corrupt);
        }
        Ok(Some(stored.local))
    }

    /// Remove `instance`'s storage for the account that is ready now. A delete
    /// cascade calls this before the message or pin that named the instance
    /// is gone.
    pub(crate) fn webxdc_storage_forget_instance(
        &self,
        instance: &str,
    ) -> Result<(), WebxdcHostError> {
        let account = match self.ready_account() {
            Ok(super::StartupAccount::Ready(identity)) => identity.account_id(),
            _ => return Err(WebxdcHostError::DeviceUnavailable),
        };
        self.webxdc_storage_forget(account, instance)
    }
}

/// The quota counts the UTF-8 bytes an app actually asked to keep.
pub(crate) fn storage_bytes(local: &BTreeMap<String, String>) -> usize {
    local
        .iter()
        .map(|(key, value)| key.len().saturating_add(value.len()))
        .fold(0_usize, usize::saturating_add)
}
