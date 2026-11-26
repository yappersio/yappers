//! P-ACCOUNT-BACKUP backup buddies: each side's latest root-signed trust statement, the
//! encrypted copies this device holds for mutually trusted friends -- and this account's own
//! newest backup, which it hands out -- and the possession checks of this account's holders.
//!
//! Every statement and file is verified before it is stored, and a held file is replaced only
//! by a verified higher version in one transaction, so a crash shows the previous copy or the
//! new one. A row this build cannot read reads as absent: startup never fails on it, and the
//! next verified statement or file replaces it.
use hub_core::{
    account_backup::{AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES},
    account_backup_buddy::SignedBackupTrust,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use hub_crypto::account_backup::{verify_account_backup, verify_backup_trust};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

#[derive(Debug, thiserror::Error)]
pub enum BackupBuddyStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("backup trust statement or file does not verify")]
    Unverified,
    #[error("backup trust statement does not involve this account")]
    NotInvolved,
    #[error("backup is held only for a mutually trusted friend")]
    NotTrusted,
    #[error("backup file is larger than the backup limit")]
    TooLarge,
    #[error("backup version is below the held copy")]
    Rollback,
    #[error("backup version conflicts with the held copy")]
    Conflict,
    /// #58/#59 data-loss rule: a newer copy that does not build on the held one (a restored,
    /// still empty account, or a stale device) never replaces it unless the owner chose a
    /// fresh start (`AccountBackupExt::may_replace`).
    #[error("backup does not build on the held copy")]
    NotDescendant,
}

impl BackupBuddyStoreError {
    /// Whether the store refused the copy because the disk is full: the one refusal a holder
    /// reports as its own (`BackupBuddyOutcome::FULL`), so the owner retries once there is room.
    #[must_use]
    pub fn is_disk_full(&self) -> bool {
        matches!(self, Self::Store(error) if error.failure_kind() == crate::StoreFailureKind::DiskFull)
    }
}

store_error_from_redb!(BackupBuddyStoreError);

/// Both sides' standing statements between this account and one friend.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupTrustStanding {
    /// This account's statement about the friend.
    pub own: Option<SignedBackupTrust>,
    /// The friend's statement about this account.
    pub peer: Option<SignedBackupTrust>,
}

impl BackupTrustStanding {
    /// Trust is mutual only while both standing statements grant it.
    #[must_use]
    pub fn mutual(&self) -> bool {
        self.own_granted() && self.peer.as_ref().is_some_and(|peer| peer.unsigned.granted)
    }

    #[must_use]
    pub fn own_granted(&self) -> bool {
        self.own.as_ref().is_some_and(|own| own.unsigned.granted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupTrustRecordOutcome {
    Recorded,
    /// An equal or later statement already stands.
    AlreadyKnown,
    /// The incoming statement is older than the held one; the held sequence is returned so the
    /// grantor can re-sign above it.
    Stale {
        held_sequence: u64,
    },
}

/// What this device holds of one account's backup, without the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldBackupMeta {
    pub owner: AccountId,
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    pub file_len: u32,
    pub received_at_ms: u64,
    /// When the owner last challenged this copy; zero before the first challenge.
    pub challenged_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldOutcome {
    Installed,
    AlreadyHeld,
}

/// The newest copy one holder proved it holds of this account's backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupHolderCheck {
    pub holder: AccountId,
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    pub verified_at_ms: u64,
}

pub struct BackupBuddyRepository<'store> {
    store: &'store Store,
}

impl Store {
    pub fn backup_buddies(&self) -> BackupBuddyRepository<'_> {
        BackupBuddyRepository { store: self }
    }
}

impl BackupBuddyRepository<'_> {
    /// Records a verified statement made by or about `local`, unless an equal or later one of
    /// the same grantor about the same grantee stands. Any number of friends may be trusted. A
    /// statement that ends mutual trust drops the copy held for the friend and the friend's
    /// possession check. A stale statement reports the held sequence instead of being lost.
    pub fn record_trust(
        &self,
        local: AccountId,
        trust: &SignedBackupTrust,
    ) -> Result<BackupTrustRecordOutcome, BackupBuddyStoreError> {
        self.record_trust_at(local, trust, hub_core::time::unix_now_ms_saturating())
    }

    /// [`Self::record_trust`] at `now_ms`: a grant beyond `now_ms + ALLOWED_CLOCK_SKEW_MS` is
    /// refused, so a clock far ahead cannot freeze trust. A revocation beyond that bound is
    /// accepted, because it fails closed. A stored statement stands at face value, even after
    /// this device's clock rolls back, so a replayed older grant cannot revive trust.
    pub fn record_trust_at(
        &self,
        local: AccountId,
        trust: &SignedBackupTrust,
        now_ms: u64,
    ) -> Result<BackupTrustRecordOutcome, BackupBuddyStoreError> {
        verify_backup_trust(trust).map_err(|_| BackupBuddyStoreError::Unverified)?;
        let unsigned = &trust.unsigned;
        let peer = if unsigned.grantor == local {
            unsigned.grantee
        } else if unsigned.grantee == local {
            unsigned.grantor
        } else {
            return Err(BackupBuddyStoreError::NotInvolved);
        };
        let limit = now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        let standing = self.trust(local, peer)?;
        let previous = if unsigned.grantor == local {
            standing.own
        } else {
            standing.peer
        };
        let far_future = unsigned.sequence > limit;
        if far_future && unsigned.granted {
            return Ok(BackupTrustRecordOutcome::Stale {
                held_sequence: previous
                    .as_ref()
                    .map_or(0, |previous| previous.unsigned.sequence.min(limit)),
            });
        }
        if !far_future && let Some(previous) = previous {
            let held_sequence = previous.unsigned.sequence;
            if unsigned.sequence < previous.unsigned.sequence {
                return Ok(BackupTrustRecordOutcome::Stale { held_sequence });
            }
            if previous.precedence() >= trust.precedence() {
                return Ok(BackupTrustRecordOutcome::AlreadyKnown);
            }
        }
        let encoded =
            encode_canonical_body(trust).map_err(|_| BackupBuddyStoreError::Unverified)?;
        let write = crate::durable_write(&self.store.database())?;
        let outcome = {
            let mut table = write.open_table(schema::BACKUP_TRUST_RECORDS)?;
            let key = trust_key(unsigned.grantor, unsigned.grantee);
            let previous = read_trust(&table, &key)?;
            if far_future && unsigned.granted {
                BackupTrustRecordOutcome::Stale {
                    held_sequence: previous
                        .as_ref()
                        .map_or(0, |previous| previous.unsigned.sequence.min(limit)),
                }
            } else if far_future {
                // A revocation from a fast clock fails closed and stands at face value.
                table.insert(key.as_slice(), encoded.as_slice())?;
                BackupTrustRecordOutcome::Recorded
            } else if let Some(previous) = previous {
                if unsigned.sequence < previous.unsigned.sequence {
                    BackupTrustRecordOutcome::Stale {
                        held_sequence: previous.unsigned.sequence,
                    }
                } else if previous.precedence() >= trust.precedence() {
                    BackupTrustRecordOutcome::AlreadyKnown
                } else {
                    table.insert(key.as_slice(), encoded.as_slice())?;
                    BackupTrustRecordOutcome::Recorded
                }
            } else {
                table.insert(key.as_slice(), encoded.as_slice())?;
                BackupTrustRecordOutcome::Recorded
            }
        };
        if outcome == BackupTrustRecordOutcome::Recorded && !unsigned.granted {
            write
                .open_table(schema::BACKUP_HELD_COPIES)?
                .remove(peer.as_bytes().as_slice())?;
            write
                .open_table(schema::BACKUP_HELD_META)?
                .remove(peer.as_bytes().as_slice())?;
            write
                .open_table(schema::BACKUP_HOLDER_CHECKS)?
                .remove(peer.as_bytes().as_slice())?;
        }
        write.commit()?;
        Ok(outcome)
    }

    /// Both standing statements between `local` and `peer`.
    pub fn trust(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<BackupTrustStanding, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::BACKUP_TRUST_RECORDS)?;
        Ok(BackupTrustStanding {
            own: read_trust(&table, &trust_key(local, peer))?,
            peer: read_trust(&table, &trust_key(peer, local))?,
        })
    }

    /// Every friend with a standing statement by or about `local`, by account.
    pub fn standings(
        &self,
        local: AccountId,
    ) -> Result<Vec<(AccountId, BackupTrustStanding)>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::BACKUP_TRUST_RECORDS)?;
        let mut standings = std::collections::BTreeMap::<AccountId, BackupTrustStanding>::new();
        for row in table.iter()? {
            let (_, value) = row?;
            let Ok(trust) = decode_canonical_body::<SignedBackupTrust>(value.value()) else {
                continue;
            };
            let (grantor, grantee) = (trust.unsigned.grantor, trust.unsigned.grantee);
            if grantor == local {
                standings.entry(grantee).or_default().own = Some(trust);
            } else if grantee == local {
                standings.entry(grantor).or_default().peer = Some(trust);
            }
        }
        Ok(standings.into_iter().collect())
    }

    /// Installs `file` as the copy of `owner`'s backup: `local`'s own newest backup, or a
    /// mutually trusted friend's. Only a verified higher version replaces the held copy. There
    /// is no quota on friends, nor any total across them: the holder pays only for the friends
    /// it chose to trust, one copy each (at most the backup file limit, 16 MiB), and the write
    /// touches that owner's rows alone. Only a full disk refuses a copy
    /// ([`BackupBuddyStoreError::is_disk_full`]); the last copy stays.
    pub fn hold(
        &self,
        local: AccountId,
        owner: AccountId,
        file: &[u8],
        now_ms: u64,
    ) -> Result<HoldOutcome, BackupBuddyStoreError> {
        if file.len() > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(BackupBuddyStoreError::TooLarge);
        }
        let verified =
            verify_account_backup(file, owner).map_err(|_| BackupBuddyStoreError::Unverified)?;
        let unsigned = &verified.envelope().unsigned;
        let incoming = HeldBackupMeta {
            owner,
            backup_version: unsigned.metadata.backup_version,
            ciphertext_hash: unsigned.ciphertext_hash,
            file_len: file.len() as u32,
            received_at_ms: now_ms,
            challenged_at_ms: 0,
        };
        let write = crate::durable_write(&self.store.database())?;
        if owner != local {
            if unsigned.ext.restored_without_lineage.is_some() {
                // A restored device that adopted nothing sealed a partial baseline. No buddy
                // takes it, even with no older copy held.
                return Err(BackupBuddyStoreError::NotDescendant);
            }
            let trust = write.open_table(schema::BACKUP_TRUST_RECORDS)?;
            let standing = BackupTrustStanding {
                own: read_trust(&trust, &trust_key(local, owner))?,
                peer: read_trust(&trust, &trust_key(owner, local))?,
            };
            if !standing.mutual() {
                return Err(BackupBuddyStoreError::NotTrusted);
            }
        }
        {
            let mut meta = write.open_table(schema::BACKUP_HELD_META)?;
            match read_meta(&meta, owner)? {
                Some(held) if incoming.backup_version < held.backup_version => {
                    return Err(BackupBuddyStoreError::Rollback);
                }
                Some(held) if incoming.backup_version == held.backup_version => {
                    if incoming.ciphertext_hash != held.ciphertext_hash {
                        return Err(BackupBuddyStoreError::Conflict);
                    }
                    return Ok(HoldOutcome::AlreadyHeld);
                }
                Some(held) if owner != local && !unsigned.ext.may_replace(held.backup_version) => {
                    return Err(BackupBuddyStoreError::NotDescendant);
                }
                Some(_) | None => {}
            }
            meta.insert(
                owner.as_bytes().as_slice(),
                encode_meta(&incoming).as_slice(),
            )?;
        }
        write
            .open_table(schema::BACKUP_HELD_COPIES)?
            .insert(owner.as_bytes().as_slice(), file)?;
        write.commit()?;
        Ok(HoldOutcome::Installed)
    }

    /// What this device holds of `owner`'s backup.
    pub fn held(&self, owner: AccountId) -> Result<Option<HeldBackupMeta>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        read_meta(&meta, owner)
    }

    /// The held file of `owner`'s backup, with its metadata, read in one snapshot.
    pub fn held_file(
        &self,
        owner: AccountId,
    ) -> Result<Option<(HeldBackupMeta, Vec<u8>)>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        let Some(held) = read_meta(&meta, owner)? else {
            return Ok(None);
        };
        let files = read.open_table(schema::BACKUP_HELD_COPIES)?;
        let Some(file) = files.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        let file = file.value().to_vec();
        Ok((file.len() == held.file_len as usize).then_some((held, file)))
    }

    /// Every copy held, this account's own included.
    pub fn held_copies(&self) -> Result<Vec<HeldBackupMeta>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        let mut held = Vec::new();
        for row in meta.iter()? {
            let (key, value) = row?;
            let Ok(owner) = <[u8; 32]>::try_from(key.value()) else {
                continue;
            };
            if let Some(copy) = decode_meta(AccountId::from_bytes(owner), value.value()) {
                held.push(copy);
            }
        }
        Ok(held)
    }

    /// The owner challenged the copy held of its backup at `now_ms`.
    pub fn mark_challenged(
        &self,
        owner: AccountId,
        now_ms: u64,
    ) -> Result<(), BackupBuddyStoreError> {
        let write = self.store.database().begin_write()?;
        {
            let mut meta = write.open_table(schema::BACKUP_HELD_META)?;
            if let Some(mut held) = read_meta(&meta, owner)? {
                held.challenged_at_ms = held.challenged_at_ms.max(now_ms);
                meta.insert(owner.as_bytes().as_slice(), encode_meta(&held).as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Stops holding `owner`'s backup. Returns whether a copy was dropped.
    pub fn drop_held(&self, owner: AccountId) -> Result<bool, BackupBuddyStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let dropped = write
            .open_table(schema::BACKUP_HELD_META)?
            .remove(owner.as_bytes().as_slice())?
            .is_some();
        write
            .open_table(schema::BACKUP_HELD_COPIES)?
            .remove(owner.as_bytes().as_slice())?;
        write.commit()?;
        Ok(dropped)
    }

    /// `holder` proved at `verified_at_ms` that it holds this version. An older version never
    /// replaces a newer verified one.
    pub fn record_holder_check(
        &self,
        check: BackupHolderCheck,
    ) -> Result<(), BackupBuddyStoreError> {
        let write = self.store.database().begin_write()?;
        {
            let mut table = write.open_table(schema::BACKUP_HOLDER_CHECKS)?;
            let previous = table
                .get(check.holder.as_bytes().as_slice())?
                .and_then(|row| decode_check(check.holder, row.value()));
            if previous.is_none_or(|previous| {
                (previous.backup_version, previous.verified_at_ms)
                    <= (check.backup_version, check.verified_at_ms)
            }) {
                table.insert(
                    check.holder.as_bytes().as_slice(),
                    encode_check(&check).as_slice(),
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Every holder's newest verified check.
    pub fn holder_checks(&self) -> Result<Vec<BackupHolderCheck>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::BACKUP_HOLDER_CHECKS)?;
        let mut checks = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let Ok(holder) = <[u8; 32]>::try_from(key.value()) else {
                continue;
            };
            if let Some(check) = decode_check(AccountId::from_bytes(holder), value.value()) {
                checks.push(check);
            }
        }
        Ok(checks)
    }
}

fn trust_key(grantor: AccountId, grantee: AccountId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(grantor.as_bytes());
    key[32..].copy_from_slice(grantee.as_bytes());
    key
}

fn read_trust(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8; 64],
) -> Result<Option<SignedBackupTrust>, BackupBuddyStoreError> {
    Ok(table
        .get(key.as_slice())?
        .and_then(|row| decode_canonical_body::<SignedBackupTrust>(row.value()).ok()))
}

fn read_meta(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
) -> Result<Option<HeldBackupMeta>, BackupBuddyStoreError> {
    Ok(table
        .get(owner.as_bytes().as_slice())?
        .and_then(|row| decode_meta(owner, row.value())))
}

fn encode_version(bytes: &mut Vec<u8>, version: AccountBackupVersion, hash: &[u8; 32]) {
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&version.counter.to_be_bytes());
    bytes.extend_from_slice(version.author_device_id.as_bytes());
    bytes.extend_from_slice(hash);
}

fn decode_version(bytes: &[u8]) -> Option<(AccountBackupVersion, [u8; 32])> {
    if bytes.len() < 74 || bytes[..2] != 1u16.to_be_bytes() {
        return None;
    }
    let version = AccountBackupVersion {
        counter: u64::from_be_bytes(bytes[2..10].try_into().ok()?),
        author_device_id: DeviceId::from_bytes(bytes[10..42].try_into().ok()?),
    };
    Some((version, bytes[42..74].try_into().ok()?))
}

// u16 format 1, u64 counter, device id, ciphertext hash, u32 length, received and challenged ms.
fn encode_meta(meta: &HeldBackupMeta) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(94);
    encode_version(&mut bytes, meta.backup_version, &meta.ciphertext_hash);
    bytes.extend_from_slice(&meta.file_len.to_be_bytes());
    bytes.extend_from_slice(&meta.received_at_ms.to_be_bytes());
    bytes.extend_from_slice(&meta.challenged_at_ms.to_be_bytes());
    bytes
}

pub(crate) fn decode_meta(owner: AccountId, bytes: &[u8]) -> Option<HeldBackupMeta> {
    if bytes.len() != 94 {
        return None;
    }
    let (backup_version, ciphertext_hash) = decode_version(bytes)?;
    Some(HeldBackupMeta {
        owner,
        backup_version,
        ciphertext_hash,
        file_len: u32::from_be_bytes(bytes[74..78].try_into().ok()?),
        received_at_ms: u64::from_be_bytes(bytes[78..86].try_into().ok()?),
        challenged_at_ms: u64::from_be_bytes(bytes[86..94].try_into().ok()?),
    })
}

// u16 format 1, u64 counter, device id, ciphertext hash, u64 verified ms.
fn encode_check(check: &BackupHolderCheck) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(82);
    encode_version(&mut bytes, check.backup_version, &check.ciphertext_hash);
    bytes.extend_from_slice(&check.verified_at_ms.to_be_bytes());
    bytes
}

fn decode_check(holder: AccountId, bytes: &[u8]) -> Option<BackupHolderCheck> {
    if bytes.len() != 82 {
        return None;
    }
    let (backup_version, ciphertext_hash) = decode_version(bytes)?;
    Some(BackupHolderCheck {
        holder,
        backup_version,
        ciphertext_hash,
        verified_at_ms: u64::from_be_bytes(bytes[74..82].try_into().ok()?),
    })
}

#[cfg(test)]
#[path = "account_backup_buddies_tests.rs"]
mod tests;
