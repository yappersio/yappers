//! A failed approval retains one record per exact device generation. The
//! joiner may still be recovering after a restart or a lost acknowledgement.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, DeviceId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS,
        PAIRING_SESSION_CONTROL_TTL_MS,
    },
};

use super::{AuthorizedPairingDevice, PairingApprovalError};
use crate::HubApp;

const JOURNAL_FILE: &str = "pairing-withdrawal.journal";
const JOURNAL_DIR: &str = "pairing-withdrawals";
// Measure from the local commit, never the remote QR's clock. This covers
// the joiner's whole control and bootstrap window plus a clock correction.
const RECOVERY_WINDOW: Duration = Duration::from_millis(
    PAIRING_SESSION_CONTROL_TTL_MS
        + PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS
        + ALLOWED_CLOCK_SKEW_MS,
);
const RECORD_BYTES: usize = 32 + 32 + 4;

/// The device generation one unfinished approval authorized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingWithdrawal {
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
}

impl PendingWithdrawal {
    fn of(authorized: &AuthorizedPairingDevice) -> Self {
        Self {
            account_id: authorized.account_id(),
            device_id: authorized.device_id(),
            device_generation: authorized.device_generation(),
        }
    }

    fn encode(self) -> [u8; RECORD_BYTES] {
        let mut bytes = [0; RECORD_BYTES];
        bytes[..32].copy_from_slice(self.account_id.as_bytes());
        bytes[32..64].copy_from_slice(self.device_id.as_bytes());
        bytes[64..].copy_from_slice(&self.device_generation.to_be_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; RECORD_BYTES] = bytes.try_into().ok()?;
        let (account, rest) = bytes.split_at(32);
        let (device, generation) = rest.split_at(32);
        Some(Self {
            account_id: AccountId::from_bytes(account.try_into().ok()?),
            device_id: DeviceId::from_bytes(device.try_into().ok()?),
            device_generation: u32::from_be_bytes(generation.try_into().ok()?),
        })
    }
}

impl HubApp {
    fn withdrawal_path(&self, record: PendingWithdrawal) -> PathBuf {
        let key = blake3::hash(&record.encode()).to_hex();
        self.store()
            .data_dir()
            .join(JOURNAL_DIR)
            .join(format!("{key}.journal"))
    }

    pub(crate) fn record_pairing_withdrawal(&self, authorized: &AuthorizedPairingDevice) {
        if !authorized.created() {
            return;
        }
        let record = PendingWithdrawal::of(authorized);
        let path = self.withdrawal_path(record);
        let written = (|| -> std::io::Result<()> {
            fs::create_dir_all(self.store().data_dir().join(JOURNAL_DIR))?;
            let temp = path.with_extension("tmp");
            let mut file = fs::File::create(&temp)?;
            file.write_all(&record.encode())?;
            file.sync_all()?;
            drop(file);
            fs::rename(temp, path)
        })();
        if let Err(error) = written {
            tracing::warn!(%error, "pairing: the withdrawal record was not written");
        }
    }

    pub(crate) fn clear_pairing_withdrawal(&self, authorized: &AuthorizedPairingDevice) {
        if authorized.created() {
            clear_record(&self.withdrawal_path(PendingWithdrawal::of(authorized)));
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn pairing_withdrawal_pending(&self) -> bool {
        self.withdrawal_records().next().is_some()
    }

    #[cfg(test)]
    pub(crate) fn expire_pairing_withdrawals_for_test(&self) {
        let expired = std::time::SystemTime::now() - RECOVERY_WINDOW - Duration::from_secs(1);
        for path in self.withdrawal_records() {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(expired)
                .unwrap();
        }
    }

    fn withdrawal_records(&self) -> impl Iterator<Item = PathBuf> {
        let directory = self.store().data_dir();
        // Account for an interrupted 0.0.3 approval in the original slot.
        let single = directory.join(JOURNAL_FILE);
        let records = fs::read_dir(directory.join(JOURNAL_DIR))
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "journal"));
        single
            .is_file()
            .then_some(single)
            .into_iter()
            .chain(records)
    }

    /// Cleanup never owns another approval's record. Missing clocks, damaged
    /// records and unavailable roots leave the pending work intact.
    pub async fn finish_pairing_withdrawals(&self) -> Result<bool, PairingApprovalError> {
        let records = self.withdrawal_records().collect::<Vec<_>>();
        if records.is_empty() {
            return Ok(false);
        }
        let devices = self
            .devices()
            .list_readonly()
            .map_err(PairingApprovalError::Withdraw)?;
        let pending = devices
            .devices
            .iter()
            .filter(|d| d.status == crate::DeviceAuthorityStatus::Pending)
            .map(|d| (d.device_id, d.device_generation))
            .collect::<std::collections::HashSet<_>>();
        let mut settled = false;
        let mut failure = None;
        for path in records {
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_file() || metadata.len() != RECORD_BYTES as u64 {
                continue;
            }
            let Some(record) = fs::read(&path)
                .ok()
                .and_then(|bytes| PendingWithdrawal::decode(&bytes))
            else {
                continue;
            };
            if record.account_id != devices.account_id
                || (path != self.store().data_dir().join(JOURNAL_FILE)
                    && path != self.withdrawal_path(record))
            {
                continue;
            }
            if !pending.contains(&(record.device_id, record.device_generation)) {
                clear_record(&path);
                settled = true;
                continue;
            }
            let age = metadata
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok());
            if age.is_none_or(|age| age < RECOVERY_WINDOW) {
                continue;
            }
            match self.finish_pairing_withdrawal(&path, record).await {
                Ok(done) => settled |= done,
                Err(error) => failure = Some(error),
            }
        }
        failure.map_or(Ok(settled), Err)
    }

    async fn finish_pairing_withdrawal(
        &self,
        path: &Path,
        record: PendingWithdrawal,
    ) -> Result<bool, PairingApprovalError> {
        let Ok(root) = self.unlock_local_root_platform_user().await else {
            return Ok(false);
        };
        if root.root().account_id() != record.account_id {
            root.lock();
            return Ok(false);
        }
        self.pairing_approval().withdraw_pending_generation(
            root,
            record.account_id,
            record.device_id,
            record.device_generation,
        )?;
        clear_record(path);
        Ok(true)
    }
}

fn clear_record(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "pairing: the withdrawal record was not removed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_reads_back_and_a_short_one_names_nothing() {
        let record = PendingWithdrawal {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 7,
        };
        assert_eq!(PendingWithdrawal::decode(&record.encode()), Some(record));
        assert_eq!(PendingWithdrawal::decode(&[0; 10]), None);
    }
}
