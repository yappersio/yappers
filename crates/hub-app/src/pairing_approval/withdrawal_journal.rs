//! M21: the device an approval authorized, kept on disk until that approval either finished
//! or withdrew it. An approval that stops in between (a panic after the authorization
//! committed) leaves the record, and the next start withdraws the device if it never
//! activated, so a pending device never stays behind counting against the device cap.
//!
//! One approval runs at a time, so the record is one small file: the account, the device and
//! its generation.

use std::{fs, io::Write, path::PathBuf};

use hub_core::ids::{AccountId, DeviceId};

use super::{AuthorizedPairingDevice, PairingApprovalError, PairingGenerationState};
use crate::HubApp;

const JOURNAL_FILE: &str = "pairing-withdrawal.journal";
const JOURNAL_TEMP: &str = "pairing-withdrawal.journal.tmp";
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
    fn pairing_withdrawal_path(&self, name: &str) -> PathBuf {
        self.store().data_dir().join(name)
    }

    /// Records the device `authorized` added before anything that may stop the approval runs.
    /// An approval that found the device already authorized added nothing and records nothing.
    pub(crate) fn record_pairing_withdrawal(&self, authorized: &AuthorizedPairingDevice) {
        if !authorized.created() {
            return;
        }
        let record = PendingWithdrawal::of(authorized).encode();
        let temp = self.pairing_withdrawal_path(JOURNAL_TEMP);
        let written = (|| {
            let mut file = fs::File::create(&temp)?;
            file.write_all(&record)?;
            file.sync_all()?;
            fs::rename(&temp, self.pairing_withdrawal_path(JOURNAL_FILE))
        })();
        if let Err(error) = written {
            tracing::warn!(%error, "pairing: the withdrawal record was not written");
        }
    }

    /// The approval finished or withdrew the device itself: the record is no longer needed.
    pub(crate) fn clear_pairing_withdrawal(&self) {
        match fs::remove_file(self.pairing_withdrawal_path(JOURNAL_FILE)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, "pairing: the withdrawal record was not removed");
            }
        }
    }

    /// Test-only: whether an unfinished approval's record waits.
    #[cfg(all(test, windows))]
    pub(crate) fn pairing_withdrawal_pending(&self) -> bool {
        self.pairing_withdrawal_path(JOURNAL_FILE).exists()
    }

    /// Finishes an approval a previous run left unfinished: a device it authorized that never
    /// activated is withdrawn under the root. `true` when a record was settled; a root that
    /// does not open without the person (an app password) keeps the record for a later start.
    pub async fn finish_pairing_withdrawals(&self) -> Result<bool, PairingApprovalError> {
        let path = self.pairing_withdrawal_path(JOURNAL_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                tracing::warn!(%error, "pairing: the withdrawal record was not read");
                return Ok(false);
            }
        };
        // A record this build cannot read names nothing it could withdraw.
        let Some(pending) = PendingWithdrawal::decode(&bytes) else {
            self.clear_pairing_withdrawal();
            return Ok(true);
        };
        let state = super::pairing_generation_state(
            self.store(),
            pending.account_id,
            pending.device_id,
            pending.device_generation,
        )?;
        if state == PairingGenerationState::Pending {
            let Ok(root) = self.unlock_local_root_platform_user().await else {
                return Ok(false);
            };
            if root.root().account_id() != pending.account_id {
                root.lock();
                self.clear_pairing_withdrawal();
                return Ok(true);
            }
            let prepared = self
                .devices()
                .prepare_revoke(pending.device_id, pending.device_generation)
                .map_err(PairingApprovalError::Withdraw)?;
            self.devices()
                .commit_revoke(root, prepared)
                .map_err(PairingApprovalError::Withdraw)?;
        }
        self.clear_pairing_withdrawal();
        Ok(true)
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
