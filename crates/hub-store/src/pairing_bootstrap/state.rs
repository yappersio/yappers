use hub_core::ids::AccountId;
use redb::{ReadableTable, ReadableTableMetadata};

use crate::schema;

use super::{
    MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL, MAX_PAIRING_BOOTSTRAPS_TOTAL, PairingBootstrapStoreError,
    value::MAX_PAIRING_BOOTSTRAP_VALUE_BYTES,
};

const PREPARED_DIGEST_DOMAIN: &str = "hub.prepared-pairing-bootstrap-mutation.v1";

/// One bootstrap row's write, prepared in a read and applied in a write only while the row is
/// still the one read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedBootstrapMutation {
    account_id: AccountId,
    expected_row: Option<Vec<u8>>,
    proposed_row: Option<Vec<u8>>,
    digest: [u8; 32],
}

pub(crate) struct CheckedBootstrapMutation<'prepared, 'write> {
    prepared: &'prepared PreparedBootstrapMutation,
    write: &'write redb::WriteTransaction,
}

impl PreparedBootstrapMutation {
    /// What the mutation writes, for a caller that binds it into a prepared step of its own.
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn proposed_row(&self) -> Option<&[u8]> {
        self.proposed_row.as_deref()
    }
}

pub(crate) fn prepare_mutation_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    proposed_row: Option<Vec<u8>>,
) -> Result<PreparedBootstrapMutation, PairingBootstrapStoreError> {
    if proposed_row
        .as_ref()
        .is_some_and(|row| row.len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES)
    {
        return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
    }
    let table = read.open_table(schema::PAIRING_BOOTSTRAPS)?;
    let expected_row = table
        .get(account_id.as_bytes().as_slice())?
        .map(|value| {
            if value.value().len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES {
                return Err(PairingBootstrapStoreError::Corrupt(
                    "pairing bootstrap value exceeds canonical bound",
                ));
            }
            Ok(value.value().to_vec())
        })
        .transpose()?;
    if let Some(proposed) = proposed_row.as_ref() {
        let rows = table.len()? + u64::from(expected_row.is_none());
        let mut bytes = proposed.len();
        for entry in table.iter()? {
            let (key, value) = entry?;
            if key.value() != account_id.as_bytes().as_slice() {
                bytes += value.value().len();
            }
        }
        if rows > MAX_PAIRING_BOOTSTRAPS_TOTAL as u64 || bytes > MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL {
            return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
        }
    }
    let digest =
        derive_prepared_digest(account_id, expected_row.as_deref(), proposed_row.as_deref());
    Ok(PreparedBootstrapMutation {
        account_id,
        expected_row,
        proposed_row,
        digest,
    })
}

pub(crate) fn check_prepared_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedBootstrapMutation,
) -> Result<CheckedBootstrapMutation<'prepared, 'write>, PairingBootstrapStoreError> {
    let table = write.open_table(schema::PAIRING_BOOTSTRAPS)?;
    let current = table.get(prepared.account_id.as_bytes().as_slice())?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if current.as_ref().map(|value| value.value()) != prepared.expected_row.as_deref() {
        return Err(PairingBootstrapStoreError::PreparedStateChanged);
    }
    Ok(CheckedBootstrapMutation { prepared, write })
}

pub(crate) fn apply_checked_in_write(
    checked: CheckedBootstrapMutation<'_, '_>,
) -> Result<(), PairingBootstrapStoreError> {
    let prepared = checked.prepared;
    let mut table = checked.write.open_table(schema::PAIRING_BOOTSTRAPS)?;
    match prepared.proposed_row.as_deref() {
        Some(row) => {
            table.insert(prepared.account_id.as_bytes().as_slice(), row)?;
        }
        None => {
            table.remove(prepared.account_id.as_bytes().as_slice())?;
        }
    }
    Ok(())
}

fn derive_prepared_digest(
    account_id: AccountId,
    expected_row: Option<&[u8]>,
    proposed_row: Option<&[u8]>,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DIGEST_DOMAIN);
    hasher.update(account_id.as_bytes());
    for row in [expected_row, proposed_row] {
        match row {
            Some(row) => {
                hasher.update(&[1]);
                hasher.update(&(row.len() as u64).to_be_bytes());
                hasher.update(row);
            }
            None => {
                hasher.update(&[0]);
            }
        }
    }
    *hasher.finalize().as_bytes()
}
