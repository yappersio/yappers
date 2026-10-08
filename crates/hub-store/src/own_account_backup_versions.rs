//! P-ACCOUNT-BACKUP: durable own-account version bookkeeping only.
//!
//! No snapshot is accepted, exported, decrypted or installed here. Observing a
//! valid root-signed envelope records a rollback floor; it does not validate its
//! payload schema or relationship carry. Export/adoption integration must check
//! current local account/device authority and the complete typed snapshot first.
//! This is independent of account_backup.rs's mnemonic-confirmation marker.
use hub_core::{
    account_backup::AccountBackupVersion,
    ids::{AccountId, DeviceId},
};
use hub_crypto::account_backup::VerifiedAccountBackup;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnAccountBackupSignedFloor {
    pub version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnAccountBackupVersionState {
    /// Includes burnt reservations: a failed export never reuses its counter.
    pub reserved_counter: u64,
    /// Highest cryptographically verified observation, independent of unfinished
    /// local reservations. An unfinished higher counter is not a signed backup.
    pub signed_floor: Option<OwnAccountBackupSignedFloor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnAccountBackupObserveOutcome {
    Advanced,
    AlreadyKnown,
}

#[derive(Debug, thiserror::Error)]
pub enum OwnAccountBackupVersionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("account backup version row is corrupt")]
    Corrupt,
    #[error("account backup counter is exhausted")]
    Exhausted,
    #[error("account backup owner does not match")]
    OwnerMismatch,
    #[error("account backup version is below the signed floor")]
    Rollback,
    #[error("account backup version has conflicting ciphertext hashes")]
    Conflict,
}

pub struct OwnAccountBackupVersionRepository<'store> {
    store: &'store Store,
}

impl Store {
    pub fn own_account_backup_versions(&self) -> OwnAccountBackupVersionRepository<'_> {
        OwnAccountBackupVersionRepository { store: self }
    }
}

impl OwnAccountBackupVersionRepository<'_> {
    pub fn state(
        &self,
        owner: AccountId,
    ) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)
            .map_err(StoreError::from)?;
        read_state(&table, owner)
    }

    /// Commits before returning a usable version. Does not sign, grant device
    /// authority, mutate account evidence, or replace the previous export blob.
    pub fn reserve(
        &self,
        owner: AccountId,
        author_device_id: DeviceId,
    ) -> Result<AccountBackupVersion, OwnAccountBackupVersionError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let version = reserve_in_write(&write, owner, author_device_id)?;
        write.commit().map_err(StoreError::from)?;
        Ok(version)
    }

    /// Accepts only Crypto's sealed verification token for exact admitted signed
    /// bytes. Recording this floor alone NEVER means the snapshot was adopted.
    /// Lower versions and equal-version/different-hash observations do not write.
    pub fn observe_signed_floor(
        &self,
        owner: AccountId,
        verified: &VerifiedAccountBackup<'_>,
    ) -> Result<OwnAccountBackupObserveOutcome, OwnAccountBackupVersionError> {
        let unsigned = &verified.envelope().unsigned;
        if unsigned.metadata.owner != owner {
            return Err(OwnAccountBackupVersionError::OwnerMismatch);
        }
        let incoming = OwnAccountBackupSignedFloor {
            version: unsigned.metadata.backup_version,
            ciphertext_hash: unsigned.ciphertext_hash,
        };
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let outcome = {
            let mut table = write
                .open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)
                .map_err(StoreError::from)?;
            let mut state = read_state(&table, owner)?;
            if let Some(previous) = state.signed_floor {
                if incoming.version < previous.version {
                    return Err(OwnAccountBackupVersionError::Rollback);
                }
                if incoming.version == previous.version {
                    if incoming.ciphertext_hash != previous.ciphertext_hash {
                        return Err(OwnAccountBackupVersionError::Conflict);
                    }
                    return Ok(OwnAccountBackupObserveOutcome::AlreadyKnown);
                }
            }
            state.reserved_counter = state.reserved_counter.max(incoming.version.counter);
            state.signed_floor = Some(incoming);
            table
                .insert(owner.as_bytes().as_slice(), encode_state(state).as_slice())
                .map_err(StoreError::from)?;
            OwnAccountBackupObserveOutcome::Advanced
        };
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }
}

fn durable(write: &mut redb::WriteTransaction) -> Result<(), OwnAccountBackupVersionError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn reserve_in_write(
    write: &redb::WriteTransaction,
    owner: AccountId,
    author_device_id: DeviceId,
) -> Result<AccountBackupVersion, OwnAccountBackupVersionError> {
    let mut table = write
        .open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)
        .map_err(StoreError::from)?;
    let mut state = read_state(&table, owner)?;
    let counter = state
        .reserved_counter
        .checked_add(1)
        .ok_or(OwnAccountBackupVersionError::Exhausted)?;
    state.reserved_counter = counter;
    table
        .insert(owner.as_bytes().as_slice(), encode_state(state).as_slice())
        .map_err(StoreError::from)?;
    Ok(AccountBackupVersion {
        counter,
        author_device_id,
    })
}

fn read_state(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
    table
        .get(owner.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|row| decode_state(row.value()))
        .transpose()
        .map(|value| value.unwrap_or_default())
}

// Exact bounded private Store encoding: u16 version=1, u64 reservation,
// u8 presence, and optionally u64 counter + fixed device-id + ciphertext hash.
fn encode_state(state: OwnAccountBackupVersionState) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(if state.signed_floor.is_some() { 83 } else { 11 });
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&state.reserved_counter.to_be_bytes());
    match state.signed_floor {
        None => bytes.push(0),
        Some(floor) => {
            bytes.push(1);
            bytes.extend_from_slice(&floor.version.counter.to_be_bytes());
            bytes.extend_from_slice(floor.version.author_device_id.as_bytes());
            bytes.extend_from_slice(&floor.ciphertext_hash);
        }
    }
    bytes
}

fn decode_state(
    bytes: &[u8],
) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
    let bad = || OwnAccountBackupVersionError::Corrupt;
    if !matches!(bytes.len(), 11 | 83) || bytes[..2] != 1u16.to_be_bytes() {
        return Err(bad());
    }
    let reserved_counter = u64::from_be_bytes(bytes[2..10].try_into().map_err(|_| bad())?);
    let signed_floor = match (bytes[10], bytes.len()) {
        (0, 11) => None,
        (1, 83) => {
            let counter = u64::from_be_bytes(bytes[11..19].try_into().map_err(|_| bad())?);
            if counter > reserved_counter {
                return Err(bad());
            }
            Some(OwnAccountBackupSignedFloor {
                version: AccountBackupVersion {
                    counter,
                    author_device_id: DeviceId::from_bytes(
                        bytes[19..51].try_into().map_err(|_| bad())?,
                    ),
                },
                ciphertext_hash: bytes[51..83].try_into().map_err(|_| bad())?,
            })
        }
        _ => return Err(bad()),
    };
    Ok(OwnAccountBackupVersionState {
        reserved_counter,
        signed_floor,
    })
}

#[cfg(test)]
mod tests;
