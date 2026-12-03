//! The effective storage quota the person agreed to for each Yapp bundle.
//! Device-local, one small JSON file per account. Missing means the host
//! maximum; a lowered declaration replaces it, a raised one is only written
//! after the gate's explicit OK.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};

use super::{DesktopState, DesktopStateError};

pub const FILE: &str = "yapp-storage-quotas.json";
const VERSION: u8 = 1;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    version: u8,
    quotas: BTreeMap<String, u64>,
}

pub struct DesktopYappStorage {
    path: PathBuf,
    document: Mutex<Document>,
}

impl DesktopYappStorage {
    #[must_use]
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let document = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Document>(&bytes).ok())
            .filter(|document| document.version == VERSION)
            .unwrap_or(Document {
                version: VERSION,
                quotas: BTreeMap::new(),
            });
        Self {
            path,
            document: Mutex::new(document),
        }
    }

    #[must_use]
    pub fn quota(&self, bundle_hash: &str, host_max: u64) -> u64 {
        self.document
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .quotas
            .get(bundle_hash)
            .copied()
            .unwrap_or(host_max)
            .min(host_max)
    }

    pub fn grant(&self, bundle_hash: &str, bytes: u64, host_max: u64) -> std::io::Result<()> {
        let bytes = bytes.min(host_max);
        {
            let mut document = self.document.lock().unwrap_or_else(PoisonError::into_inner);
            if document.quotas.get(bundle_hash) == Some(&bytes) {
                return Ok(());
            }
            document.quotas.insert(bundle_hash.to_owned(), bytes);
            let encoded = serde_json::to_vec(&*document)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            std::fs::write(&self.path, encoded)?;
        }
        Ok(())
    }
}

impl DesktopState {
    /// The effective quota for a Yapp bundle: the person's answer, clamped to
    /// the host maximum, else the host maximum.
    #[must_use]
    pub(crate) fn yapp_storage_quota(&self, bundle_hash: &[u8; 32]) -> u64 {
        self.yapp_storage.quota(
            &data_encoding::HEXLOWER.encode(bundle_hash),
            crate::state::webxdc::WEBXDC_STORAGE_QUOTA_BYTES as u64,
        )
    }

    /// Records the person's answer from the open gate. A value above the host
    /// maximum is clamped, never refused, so a stale manifest cannot lock the
    /// app out.
    pub(crate) fn answer_yapp_storage_quota(
        &self,
        bundle_hash: &[u8; 32],
        bytes: u64,
    ) -> Result<(), DesktopStateError> {
        self.yapp_storage
            .grant(
                &data_encoding::HEXLOWER.encode(bundle_hash),
                bytes,
                crate::state::webxdc::WEBXDC_STORAGE_QUOTA_BYTES as u64,
            )
            .map_err(|_| DesktopStateError::StateUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quota_is_clamped_persisted_and_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let store = DesktopYappStorage::open(temp.path());
        assert_eq!(store.quota("a".repeat(64).as_str(), 5), 5);
        store.grant("a".repeat(64).as_str(), 9, 5).unwrap();
        assert_eq!(store.quota("a".repeat(64).as_str(), 5), 5);
        drop(store);
        let store = DesktopYappStorage::open(temp.path());
        assert_eq!(store.quota("a".repeat(64).as_str(), 5), 5);
        store.grant("a".repeat(64).as_str(), 0, 5).unwrap();
        assert_eq!(store.quota("a".repeat(64).as_str(), 5), 0);
    }
}
