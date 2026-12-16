//! P-ACCOUNT-BACKUP backup buddies: each side's latest root-signed trust statement, the
//! encrypted copies this device holds for mutually trusted friends -- and this account's own
//! newest backup, which it hands out -- and the possession checks of this account's holders.
//!
//! An independent branch can occupy a vacant slot. A signed base from
//! the held device can advance its branch across missed exports. Verify
//! each file separately and set damaged rows aside before repairing them.
use hub_core::{
    account_backup::{
        AccountBackupExt, AccountBackupFormatError, AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES,
    },
    account_backup_buddy::SignedBackupTrust,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use hub_crypto::account_backup::{
    AccountBackupCryptoError, verify_account_backup, verify_backup_trust,
};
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

/// Which of a friend's two held copies (A5). This account's own newest backup is always
/// [`Self::Chained`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldSlot {
    /// The first branch, or our own newest export.
    Chained,
    /// An independent branch, including a restored device's partial baseline.
    Other,
}

impl HeldSlot {
    const fn byte(self) -> u8 {
        match self {
            Self::Chained => 0,
            Self::Other => 1,
        }
    }
}

/// Both copies held of one owner's backup, each with its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeldBackupFiles {
    pub chained: Option<(HeldBackupMeta, Vec<u8>)>,
    pub other: Option<(HeldBackupMeta, Vec<u8>)>,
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
        if outcome == BackupTrustRecordOutcome::Recorded {
            if !unsigned.granted {
                remove_held(&write, peer)?;
            }
            // A check belongs to the exact pair of statements at challenge time.
            // Even another grant starts a new revision.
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

    /// Local exports advance independently. Friend copies can fill an empty slot
    /// or name the held version or a later base from the same device. A counter
    /// alone or a fresh start cannot displace an independent copy.
    pub fn hold(
        &self,
        local: AccountId,
        owner: AccountId,
        file: &[u8],
        now_ms: u64,
    ) -> Result<HoldOutcome, BackupBuddyStoreError> {
        let standing = (local != owner)
            .then(|| self.trust(local, owner))
            .transpose()?;
        let commit = self.prepare_hold(local, owner, file, now_ms, standing.as_ref())?;
        commit()
    }

    /// Verify the offered file and inspect this owner's two slots outside the
    /// writer. The protocol admits only the returned commit under its Off guard.
    pub fn prepare_hold<'a>(
        &'a self,
        local: AccountId,
        owner: AccountId,
        file: &'a [u8],
        now_ms: u64,
        standing: Option<&'a BackupTrustStanding>,
    ) -> Result<
        impl FnOnce() -> Result<HoldOutcome, BackupBuddyStoreError> + 'a,
        BackupBuddyStoreError,
    > {
        if owner != local && !standing.is_some_and(BackupTrustStanding::mutual) {
            return Err(BackupBuddyStoreError::NotTrusted);
        }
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
        let (slots, target, outcome, repair) = {
            let read = self.store.database().begin_read()?;
            let meta = read.open_table(schema::BACKUP_HELD_META)?;
            let files = read.open_table(schema::BACKUP_HELD_COPIES)?;
            let inspect = |slot| inspect_slot(&meta, &files, owner, slot, |_| ());
            let slots = [
                (HeldSlot::Chained, inspect(HeldSlot::Chained)?),
                (HeldSlot::Other, inspect(HeldSlot::Other)?),
            ];
            let (target, outcome) = select_slot(local, &incoming, &unsigned.ext, &slots)?;
            let repair = if slots.iter().any(|(slot, state)| {
                *slot == target && matches!(state, Slot::Isolated | Slot::Damaged(_))
            }) {
                let key = held_key(owner, target);
                Some(prepare_repair(
                    key,
                    meta.get(key.as_slice())?,
                    files.get(key.as_slice())?,
                ))
            } else {
                None
            };
            (slots, target, outcome, repair)
        };
        Ok(move || {
            let write = crate::durable_write(&self.store.database())?;
            if let Some(expected) = standing {
                require_standing(&write, local, owner, expected)?;
            }
            // All changes to a file and its descriptor commit together. Never
            // apply a precomputed decision to a slot another writer replaced.
            {
                let meta = write.open_table(schema::BACKUP_HELD_META)?;
                for (slot, before) in slots {
                    let key = held_key(owner, slot);
                    let row = meta.get(key.as_slice())?;
                    let unchanged = match before {
                        Slot::Empty if slot == target => {
                            row.is_none()
                                && write
                                    .open_table(schema::BACKUP_HELD_COPIES)?
                                    .get(key.as_slice())?
                                    .is_none()
                        }
                        Slot::Empty => row.is_none(),
                        // An isolated own copy gets a byte-for-byte check below.
                        Slot::Isolated => slot != target || repair.is_some(),
                        Slot::Valid(expected, ()) | Slot::Damaged(expected) => row
                            .and_then(|v| decode_meta(owner, v.value()))
                            .is_some_and(|current| same_copy(&current, &expected)),
                    };
                    if !unchanged {
                        return Err(BackupBuddyStoreError::Conflict);
                    }
                }
            }
            if outcome == HoldOutcome::Installed {
                if let Some(preserve) = repair {
                    preserve(&write)?;
                }
                put_copy(&write, target, &incoming, file)?;
                write.commit()?;
            }
            Ok(outcome)
        })
    }

    /// The chained copy held of `owner`'s backup (this account's own newest backup for
    /// `local`), without the file.
    pub fn held(&self, owner: AccountId) -> Result<Option<HeldBackupMeta>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        read_meta(&meta, owner, HeldSlot::Chained)
    }

    /// The chained copy of `owner`'s backup (this account's own newest backup for `local`),
    /// with its metadata, read in one snapshot.
    pub fn held_file(
        &self,
        owner: AccountId,
    ) -> Result<Option<(HeldBackupMeta, Vec<u8>)>, BackupBuddyStoreError> {
        Ok(self.held_files(owner)?.chained)
    }

    /// Both copies held of `owner`'s backup, read in one snapshot.
    pub fn held_files(&self, owner: AccountId) -> Result<HeldBackupFiles, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        let files = read.open_table(schema::BACKUP_HELD_COPIES)?;
        let slot = |slot| -> Result<_, BackupBuddyStoreError> {
            Ok(
                match inspect_slot(&meta, &files, owner, slot, <[u8]>::to_vec)? {
                    Slot::Valid(held, bytes) => Some((held, bytes)),
                    _ => None,
                },
            )
        };
        Ok(HeldBackupFiles {
            chained: slot(HeldSlot::Chained)?,
            other: slot(HeldSlot::Other)?,
        })
    }

    /// One descriptor per owner for scheduling. Adjacent keys are ordered by
    /// owner, then slot, so a broken first row cannot hide the other one.
    pub fn held_copies(&self) -> Result<Vec<HeldBackupMeta>, BackupBuddyStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        let mut held = Vec::new();
        let mut previous = None;
        for row in meta.iter()? {
            let (key, value) = row?;
            let Some((owner, _)) = decode_held_key(key.value()) else {
                continue;
            };
            if previous != Some(owner)
                && let Some(copy) = decode_meta(owner, value.value())
            {
                held.push(copy);
                previous = Some(owner);
            }
        }
        Ok(held)
    }

    /// Stamp only the verified files used in this reply. Never rewrite a
    /// damaged neighbor or mark a concurrent replacement as challenged.
    pub fn mark_challenged(
        &self,
        local: AccountId,
        owner: AccountId,
        expected: &BackupTrustStanding,
        copies: &HeldBackupFiles,
        now_ms: u64,
    ) -> Result<(), BackupBuddyStoreError> {
        let write = self.store.database().begin_write()?;
        require_standing(&write, local, owner, expected)?;
        {
            let mut meta = write.open_table(schema::BACKUP_HELD_META)?;
            for (slot, file) in [
                (HeldSlot::Chained, &copies.chained),
                (HeldSlot::Other, &copies.other),
            ] {
                if let Some((verified, _)) = file {
                    let mut held = read_meta(&meta, owner, slot)?
                        .filter(|current| same_copy(current, verified))
                        .ok_or(BackupBuddyStoreError::Conflict)?;
                    held.challenged_at_ms = held.challenged_at_ms.max(now_ms);
                    meta.insert(
                        held_key(owner, slot).as_slice(),
                        encode_meta(&held).as_slice(),
                    )?;
                }
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Stops holding `owner`'s backup. Returns whether a copy was dropped.
    pub fn drop_held(&self, owner: AccountId) -> Result<bool, BackupBuddyStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let dropped = remove_held(&write, owner)?;
        write
            .open_table(schema::BACKUP_HOLDER_CHECKS)?
            .remove(owner.as_bytes().as_slice())?;
        write.commit()?;
        Ok(dropped)
    }

    /// A challenge may have waited on the network. Verify the local file again
    /// without copying it or keeping a writer or policy permit during hashing.
    pub fn prepare_holder_check<'a>(
        &'a self,
        local: AccountId,
        expected: &'a BackupTrustStanding,
        check: BackupHolderCheck,
    ) -> Result<impl FnOnce() -> Result<(), BackupBuddyStoreError> + 'a, BackupBuddyStoreError>
    {
        let read = self.store.database().begin_read()?;
        let meta = read.open_table(schema::BACKUP_HELD_META)?;
        let files = read.open_table(schema::BACKUP_HELD_COPIES)?;
        let Slot::Valid(held, ()) = inspect_slot(&meta, &files, local, HeldSlot::Chained, |_| ())?
        else {
            return Err(BackupBuddyStoreError::Unverified);
        };
        if held.backup_version != check.backup_version
            || held.ciphertext_hash != check.ciphertext_hash
        {
            return Err(BackupBuddyStoreError::Conflict);
        }
        Ok(move || self.record_holder_check(held, expected, check))
    }

    fn record_holder_check(
        &self,
        verified: HeldBackupMeta,
        expected: &BackupTrustStanding,
        check: BackupHolderCheck,
    ) -> Result<(), BackupBuddyStoreError> {
        let write = self.store.database().begin_write()?;
        require_standing(&write, verified.owner, check.holder, expected)?;
        let meta = write.open_table(schema::BACKUP_HELD_META)?;
        let current = read_meta(&meta, verified.owner, HeldSlot::Chained)?;
        drop(meta);
        if !current.is_some_and(|held| same_copy(&held, &verified)) {
            return Err(BackupBuddyStoreError::Conflict);
        }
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

/// A held copy's row key: the owner, then its slot.
fn held_key(owner: AccountId, slot: HeldSlot) -> [u8; 33] {
    let mut key = [0; 33];
    key[..32].copy_from_slice(owner.as_bytes());
    key[32] = slot.byte();
    key
}

/// The owner and slot a held copy's row key names.
pub(crate) fn decode_held_key(key: &[u8]) -> Option<(AccountId, HeldSlot)> {
    let (owner, slot) = key.split_first_chunk::<32>()?;
    let slot = match slot {
        [0] => HeldSlot::Chained,
        [1] => HeldSlot::Other,
        _ => return None,
    };
    Some((AccountId::from_bytes(*owner), slot))
}

fn read_meta(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
    slot: HeldSlot,
) -> Result<Option<HeldBackupMeta>, BackupBuddyStoreError> {
    Ok(table
        .get(held_key(owner, slot).as_slice())?
        .and_then(|row| decode_meta(owner, row.value())))
}

fn put_copy(
    write: &redb::WriteTransaction,
    slot: HeldSlot,
    meta: &HeldBackupMeta,
    file: &[u8],
) -> Result<(), BackupBuddyStoreError> {
    let key = held_key(meta.owner, slot);
    write
        .open_table(schema::BACKUP_HELD_META)?
        .insert(key.as_slice(), encode_meta(meta).as_slice())?;
    write
        .open_table(schema::BACKUP_HELD_COPIES)?
        .insert(key.as_slice(), file)?;
    Ok(())
}

/// Keep both raw rows under the same extended key in their original tables.
/// Only the 33-byte live keys are eligible for scheduling or retrieval.
fn repair_key(key: &[u8; 33], digest: &[u8; 32]) -> Vec<u8> {
    [key.as_slice(), b"/repair/1/", digest].concat()
}

/// Retain just the damaged pair from the read snapshot. Hash it outside the
/// writer, distinguishing absent rows from empty ones and framing each part.
fn prepare_repair(
    key: [u8; 33],
    meta: Option<redb::AccessGuard<'static, &'static [u8]>>,
    file: Option<redb::AccessGuard<'static, &'static [u8]>>,
) -> impl FnOnce(&redb::WriteTransaction) -> Result<(), BackupBuddyStoreError> {
    let mut hash = blake3::Hasher::new();
    for row in [&meta, &file] {
        if let Some(row) = row {
            let bytes = row.value();
            hash.update(&(bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        } else {
            hash.update(&u64::MAX.to_be_bytes());
        }
    }
    let archive = repair_key(&key, hash.finalize().as_bytes());
    move |write| {
        for (table, row) in [
            (schema::BACKUP_HELD_META, meta),
            (schema::BACKUP_HELD_COPIES, file),
        ] {
            let mut table = write.open_table(table)?;
            let expected = row.as_ref().map(|v| v.value());
            // Even a repair of the very same version can change the file
            // without changing the descriptor while this offer is pending.
            if table.get(key.as_slice())?.as_ref().map(|v| v.value()) != expected {
                return Err(BackupBuddyStoreError::Conflict);
            }
            if let Some(previous) = table.get(archive.as_slice())? {
                if Some(previous.value()) != expected {
                    return Err(BackupBuddyStoreError::Conflict);
                }
            } else if let Some(bytes) = expected {
                table.insert(archive.as_slice(), bytes)?;
            }
        }
        Ok(())
    }
}

/// Only a missing pair is vacant. An isolated friend slot has no reliable
/// version to continue. A damaged payload still has a readable descriptor.
enum Slot<T> {
    Empty,
    Isolated,
    Damaged(HeldBackupMeta),
    Valid(HeldBackupMeta, T),
}

fn same_copy(a: &HeldBackupMeta, b: &HeldBackupMeta) -> bool {
    a.owner == b.owner
        && a.backup_version == b.backup_version
        && a.ciphertext_hash == b.ciphertext_hash
        && a.file_len == b.file_len
}

fn inspect_slot<T>(
    meta: &impl ReadableTable<&'static [u8], &'static [u8]>,
    files: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
    slot: HeldSlot,
    keep: impl FnOnce(&[u8]) -> T,
) -> Result<Slot<T>, BackupBuddyStoreError> {
    let key = held_key(owner, slot);
    let file = files.get(key.as_slice())?;
    let Some(row) = meta.get(key.as_slice())? else {
        return Ok(if file.is_some() {
            Slot::Isolated
        } else {
            Slot::Empty
        });
    };
    let Some(held) = decode_meta(owner, row.value()) else {
        return Ok(Slot::Isolated);
    };
    let Some(file) = file else {
        return Ok(Slot::Damaged(held));
    };
    let bytes = file.value();
    match verify_account_backup(bytes, owner) {
        Ok(verified) => {
            let unsigned = &verified.envelope().unsigned;
            if bytes.len() != held.file_len as usize
                || unsigned.metadata.backup_version != held.backup_version
                || unsigned.ciphertext_hash != held.ciphertext_hash
            {
                return Ok(Slot::Isolated);
            }
            Ok(Slot::Valid(held, keep(bytes)))
        }
        Err(AccountBackupCryptoError::Format(AccountBackupFormatError::NeedsNewerApp)) => {
            Ok(Slot::Isolated)
        }
        Err(_) => Ok(Slot::Damaged(held)),
    }
}

fn select_slot(
    local: AccountId,
    incoming: &HeldBackupMeta,
    lineage: &AccountBackupExt,
    slots: &[(HeldSlot, Slot<()>); 2],
) -> Result<(HeldSlot, HoldOutcome), BackupBuddyStoreError> {
    let mut empty = None;
    let mut continuation = None;
    let own = local == incoming.owner;
    for (slot, state) in slots {
        if own && *slot != HeldSlot::Chained {
            continue;
        }
        let held = match state {
            Slot::Empty => {
                empty.get_or_insert(*slot);
                continue;
            }
            Slot::Isolated if own => return Ok((*slot, HoldOutcome::Installed)),
            Slot::Isolated => continue,
            Slot::Valid(meta, ()) | Slot::Damaged(meta) => meta,
        };
        if held.backup_version == incoming.backup_version {
            if !same_copy(held, incoming) {
                return Err(BackupBuddyStoreError::Conflict);
            }
            let outcome = if matches!(state, Slot::Valid(..)) {
                HoldOutcome::AlreadyHeld
            } else {
                HoldOutcome::Installed
            };
            return Ok((*slot, outcome));
        }
        if own {
            if incoming.backup_version < held.backup_version {
                return Err(BackupBuddyStoreError::Rollback);
            }
            return Ok((*slot, HoldOutcome::Installed));
        }
        // A holder may already have two versions from one device. Continue
        // the closest eligible one, preferring the exact base in either slot.
        let version = held.backup_version;
        if lineage.fresh_start.is_none()
            && let Some(base) = lineage.based_on
            && base.author_device_id == version.author_device_id
            && base.counter >= version.counter
            && incoming.backup_version.counter > version.counter
            && continuation.is_none_or(|(counter, _)| counter < version.counter)
        {
            continuation = Some((version.counter, *slot));
        }
    }
    continuation
        .map(|(_, slot)| slot)
        .or(empty)
        .map(|slot| (slot, HoldOutcome::Installed))
        .ok_or(BackupBuddyStoreError::Conflict)
}

fn require_standing(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    expected: &BackupTrustStanding,
) -> Result<(), BackupBuddyStoreError> {
    let trust = write.open_table(schema::BACKUP_TRUST_RECORDS)?;
    if !expected.mutual()
        || read_trust(&trust, &trust_key(local, peer))? != expected.own
        || read_trust(&trust, &trust_key(peer, local))? != expected.peer
    {
        return Err(BackupBuddyStoreError::NotTrusted);
    }
    Ok(())
}

/// A withdrawal covers the owner's live copies and their repair rows.
fn remove_held(
    write: &redb::WriteTransaction,
    owner: AccountId,
) -> Result<bool, BackupBuddyStoreError> {
    let mut dropped = false;
    for slot in [HeldSlot::Chained, HeldSlot::Other] {
        let key = held_key(owner, slot);
        let first = repair_key(&key, &[0; 32]);
        let last = repair_key(&key, &[u8::MAX; 32]);
        for table in [schema::BACKUP_HELD_META, schema::BACKUP_HELD_COPIES] {
            let mut table = write.open_table(table)?;
            dropped |= table.remove(key.as_slice())?.is_some();
            table.retain_in(first.as_slice()..=last.as_slice(), |k, _| {
                k.len() != first.len()
            })?;
        }
    }
    Ok(dropped)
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
    let file_len = u32::from_be_bytes(bytes[74..78].try_into().ok()?);
    if !(1..=MAX_ACCOUNT_BACKUP_BYTES).contains(&(file_len as usize)) {
        return None;
    }
    Some(HeldBackupMeta {
        owner,
        backup_version,
        ciphertext_hash,
        file_len,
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
