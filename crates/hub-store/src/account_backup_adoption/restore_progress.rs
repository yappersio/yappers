//! Recovery search progress under additive keys in RESTORE_BACKUP_SEARCH.
//! An adopted floor may advance on merge. Only an install can record the
//! delivered identity. A branch needs its own durable intent across a crash.
use super::{
    AccountBackupAdoptionError, AccountBackupAdoptionRepository, BackupDecisionMode,
    DecisionAction, HEADER_BYTES, PendingAccountBackupAdoption, RestoreDecisionIdentity,
    ReviewedBackupDecision, active_decision, bind_restore, decode_held, decode_version,
    encode_version,
};
use crate::{StoreError, schema};
use hub_core::{account_backup::AccountBackupVersion, ids::AccountId};
use hub_crypto::account_backup::verify_account_backup;
use redb::{ReadableDatabase, ReadableTable};

/// A verified state file, including the generation when its signer recorded one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RestoreCopyKey {
    pub owner: AccountId,
    pub version: AccountBackupVersion,
    pub author_generation: Option<u32>,
    pub ciphertext_hash: [u8; 32],
}

impl RestoreCopyKey {
    pub fn verify(owner: AccountId, blob: &[u8]) -> Result<Self, AccountBackupAdoptionError> {
        let verified = verify_account_backup(blob, owner)
            .map_err(|_| AccountBackupAdoptionError::Unverified)?;
        let unsigned = &verified.envelope().unsigned;
        Ok(Self {
            owner,
            version: unsigned.metadata.backup_version,
            author_generation: unsigned.ext.author_device_generation,
            ciphertext_hash: unsigned.ciphertext_hash,
        })
    }
}

/// The last actual state installation. Sealing and additive merges never change this row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InstalledRestoreBackup {
    pub key: RestoreCopyKey,
    pub contacts: usize,
    pub contacts_waiting: usize,
    pub contacts_failed: usize,
    pub spaces: usize,
    pub records_left: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RestoreBranchState {
    Merging,
    Complete,
    Incomplete,
}

fn progress_prefix(identity: RestoreDecisionIdentity) -> Vec<u8> {
    [b"restore-progress/1/".as_slice(), &identity.anchor_key()].concat()
}

fn progress_key(
    search: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    version: Option<AccountBackupVersion>,
) -> Result<Vec<u8>, StoreError> {
    let mut key = progress_prefix(identity);
    key.extend_from_slice(&crate::restore_backup_search::window_revision(search)?.to_be_bytes());
    let window = crate::restore_backup_search::checked_window(search)?
        .ok_or(StoreError::IdentityInitConflict)?;
    key.extend_from_slice(&window.opened_ms.to_be_bytes());
    if let Some(version) = version {
        encode_version(&mut key, version);
    }
    Ok(key)
}

fn progress_row<T: serde::de::DeserializeOwned>(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<T>, StoreError> {
    let Some(row) = table.get(key)? else {
        return Ok(None);
    };
    let (value, tail) = postcard::take_from_bytes(row.value())
        .map_err(|_| StoreError::Corrupt("restore progress"))?;
    if !tail.is_empty() {
        return Err(StoreError::Corrupt("restore progress"));
    }
    Ok(Some(value))
}

fn branch_state(
    search: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    copy: RestoreCopyKey,
) -> Result<Option<RestoreBranchState>, AccountBackupAdoptionError> {
    let key = progress_key(search, identity, Some(copy.version))?;
    let Some((saved, state)) = progress_row::<(RestoreCopyKey, RestoreBranchState)>(search, &key)?
    else {
        return Ok(None);
    };
    if saved != copy {
        return Err(AccountBackupAdoptionError::Superseded);
    }
    Ok(Some(state))
}

fn installed(
    search: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
) -> Result<Option<InstalledRestoreBackup>, StoreError> {
    let key = progress_key(search, identity, None)?;
    let value = progress_row::<InstalledRestoreBackup>(search, &key)?;
    if value.is_some_and(|saved| saved.key.owner != identity.owner) {
        return Err(StoreError::Corrupt("installed restore owner"));
    }
    Ok(value)
}

pub(super) fn at_or_below_install(
    search: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    version: AccountBackupVersion,
) -> Result<bool, StoreError> {
    Ok(
        installed(search, identity)?
            .is_some_and(|done| version.counter <= done.key.version.counter),
    )
}

impl AccountBackupAdoptionRepository<'_> {
    /// A Settings selection belongs to its file importer, including while
    /// unbegun. Do not ask the restore-only decision loader to authorize it.
    pub fn pending_restore_offer(
        &self,
        owner: AccountId,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
        let Some(row) = table.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        if active_decision(&read.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?
            .is_some_and(|(review, _)| review.mode == BackupDecisionMode::Settings)
        {
            return Ok(None);
        }
        decode_held(owner, Some(row.value()))
    }

    pub fn installed_restore(
        &self,
        owner: AccountId,
    ) -> Result<Option<InstalledRestoreBackup>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let identity = self.read_binding(&read, owner, true)?.0;
        Ok(installed(
            &read.open_table(schema::RESTORE_BACKUP_SEARCH)?,
            identity,
        )?)
    }

    pub fn restore_branch(
        &self,
        copy: RestoreCopyKey,
    ) -> Result<Option<RestoreBranchState>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let identity = self.read_binding(&read, copy.owner, true)?.0;
        branch_state(
            &read.open_table(schema::RESTORE_BACKUP_SEARCH)?,
            identity,
            copy,
        )
    }

    /// Record the actual install separately from optional settings delivery. The begun
    /// decision and its history remain active until the embedder acknowledges that decision.
    pub fn record_restore_install(
        &self,
        result: InstalledRestoreBackup,
        review: Option<&ReviewedBackupDecision>,
        complete: bool,
    ) -> Result<(), AccountBackupAdoptionError> {
        let owner = result.key.owner;
        let write = crate::durable_write(&self.store.database())?;
        let identity = self.binding(&write, owner, true)?.0;
        {
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let held = decode_held(owner, row.as_ref().map(|row| row.value()))?
                .filter(|pending| pending.begun)
                .ok_or(AccountBackupAdoptionError::Changed)?;
            if RestoreCopyKey::verify(owner, held.blob())? != result.key
                || active_decision(&search, owner)?
                    .as_ref()
                    .map(|(saved, _)| saved)
                    != review
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            if let Some(review) = review {
                let BackupDecisionMode::Restore { source, .. } = review.mode else {
                    return Err(AccountBackupAdoptionError::Changed);
                };
                if review.context.identity != identity
                    || !review.matches(&held)
                    || review.context.window_revision
                        != crate::restore_backup_search::window_revision(&search)?
                    || !crate::restore_backup_search::settle_decision_attempt(
                        &mut search,
                        identity,
                        review
                            .context
                            .window
                            .ok_or(AccountBackupAdoptionError::Changed)?,
                        source,
                    )?
                {
                    return Err(AccountBackupAdoptionError::Changed);
                }
            }
            let key = progress_key(&search, identity, None)?;
            installed(&search, identity)?;
            let bytes = postcard::to_allocvec(&result)
                .map_err(|_| StoreError::Corrupt("restore result"))?;
            search.insert(key.as_slice(), bytes.as_slice())?;
            save_branch(
                &mut search,
                identity,
                result.key,
                held.blob(),
                if complete {
                    RestoreBranchState::Complete
                } else {
                    RestoreBranchState::Incomplete
                },
            )?;
        }
        write.commit()?;
        Ok(())
    }

    /// Commit merge-only intent before the first additive write. Retirement compares the
    /// whole file again, so a new pick, begun work or another holder's offer survives.
    pub fn record_restore_merge(
        &self,
        expected: RestoreCopyKey,
        blob: &[u8],
        state: RestoreBranchState,
    ) -> Result<(), AccountBackupAdoptionError> {
        self.record_merge(expected, blob, state, None)
    }

    /// A direct ask for a secondary can arrive after that same file was
    /// deferred. Bind its transition to merge-only intent to the exact
    /// deferred friend decision, without consuming file or settings work.
    pub fn begin_requested_merge(
        &self,
        expected: RestoreCopyKey,
        blob: &[u8],
        deferred: &ReviewedBackupDecision,
    ) -> Result<(), AccountBackupAdoptionError> {
        self.record_merge(expected, blob, RestoreBranchState::Merging, Some(deferred))
    }

    fn record_merge(
        &self,
        expected: RestoreCopyKey,
        blob: &[u8],
        state: RestoreBranchState,
        deferred: Option<&ReviewedBackupDecision>,
    ) -> Result<(), AccountBackupAdoptionError> {
        let owner = expected.owner;
        let copy = RestoreCopyKey::verify(owner, blob)?;
        let merge_row = deferred
            .map(|_| super::prepare(owner, blob, super::NEWEST_ROW_KIND).map(|(_, row)| row))
            .transpose()?;
        let write = crate::durable_write(&self.store.database())?;
        let identity = self.binding(&write, owner, true)?.0;
        {
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if installed(&search, identity)?.map(|saved| saved.key) != Some(expected) {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let previous = branch_state(&search, identity, copy)?;
            if previous != Some(state)
                && !matches!(
                    (previous, state),
                    (None, RestoreBranchState::Merging)
                        | (
                            Some(RestoreBranchState::Incomplete),
                            RestoreBranchState::Merging
                        )
                        | (
                            Some(RestoreBranchState::Merging),
                            RestoreBranchState::Complete | RestoreBranchState::Incomplete
                        )
                )
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let mut adoptions = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = adoptions.get(owner.as_bytes().as_slice())?;
            let matching = row
                .as_ref()
                .is_some_and(|row| row.value().get(HEADER_BYTES..) == Some(blob));
            if deferred.is_some() && !matching {
                return Err(AccountBackupAdoptionError::Changed);
            }
            if matching {
                let held = decode_held(owner, row.as_ref().map(|row| row.value()))?
                    .ok_or(AccountBackupAdoptionError::Changed)?;
                if held.begun {
                    return Err(AccountBackupAdoptionError::Changed);
                }
                let active = active_decision(&search, owner)?;
                if let Some(review) = deferred {
                    if copy.version.counter > expected.version.counter
                        || !review.deferred_friend()
                        || review.context.identity != identity
                        || review.context.window_revision
                            != crate::restore_backup_search::window_revision(&search)?
                        || !review.matches(&held)
                        || active.as_ref().map(|(saved, _)| saved) != Some(review)
                    {
                        return Err(AccountBackupAdoptionError::Changed);
                    }
                    review.checked_history(&search)?;
                    crate::restore_backup_search::remove_decision(
                        &mut search,
                        &review.key(),
                        owner,
                    )?;
                    search.remove(super::active_key(owner).as_slice())?;
                } else if held.chosen || active.is_some() {
                    return Err(AccountBackupAdoptionError::Changed);
                }
                drop(row);
                // Keep this as the pending source across a crash. The branch
                // recorded in the same writer can only resume additively.
                if let Some(row) = merge_row {
                    adoptions.insert(owner.as_bytes().as_slice(), row.as_slice())?;
                } else if state != RestoreBranchState::Merging {
                    adoptions.remove(owner.as_bytes().as_slice())?;
                }
            }
            save_branch(&mut search, identity, copy, blob, state)?;
        }
        write.commit()?;
        Ok(())
    }
}

fn save_branch(
    search: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
    copy: RestoreCopyKey,
    blob: &[u8],
    state: RestoreBranchState,
) -> Result<(), AccountBackupAdoptionError> {
    branch_state(search, identity, copy)?;
    let key = progress_key(search, identity, Some(copy.version))?;
    let bytes =
        postcard::to_allocvec(&(copy, state)).map_err(|_| StoreError::Corrupt("restore branch"))?;
    search.insert(key.as_slice(), bytes.as_slice())?;
    let found = crate::restore_backup_search::found_copy_key(&copy.ciphertext_hash);
    if let Some(row) = search.get(found.as_slice())? {
        if row.value() != blob {
            return Err(StoreError::IdentityInitConflict.into());
        }
    } else if state != RestoreBranchState::Complete {
        return Err(AccountBackupAdoptionError::Changed);
    }
    if state == RestoreBranchState::Complete {
        search.remove(found.as_slice())?;
        crate::restore_backup_search::forget_found_index(search, identity, &found)?;
    }
    Ok(())
}

impl AccountBackupAdoptionRepository<'_> {
    /// Stage a review of the exact held offer in a live search, including
    /// after Skip or settlement. This never begins an import.
    pub fn defer_restore_offer(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        self.commit_reviewed(review, blob, history, now_ms, DecisionAction::DeferOffer)
    }

    /// Confirm only the deferred offer after a fresh review of the current
    /// attempt, window and floors. Ordinary select/begin/confirm stay strict.
    pub fn confirm_restore_offer(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        self.commit_reviewed(review, blob, history, now_ms, DecisionAction::ConfirmOffer)
    }

    pub fn restore_anchor(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<Option<AccountBackupVersion>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let search = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(super::decision_anchor(&search, identity)?)
    }

    /// This key exists only after the old sealed file was successfully
    /// examined. Discovery can have raised the attempt floor before then.
    pub fn anchor_imported(
        &self,
        identity: RestoreDecisionIdentity,
    ) -> Result<bool, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(progress_prefix(identity).as_slice())? else {
            return Ok(false);
        };
        let imported = decode_version(row.value())?;
        let current = table
            .get(identity.anchor_key().as_slice())?
            .map(|row| decode_version(row.value()))
            .transpose()?;
        if current.is_none_or(|version| version < imported) {
            return Err(StoreError::Corrupt("missing imported restore anchor").into());
        }
        Ok(true)
    }

    pub fn raise_restore_anchor(
        &self,
        identity: RestoreDecisionIdentity,
        version: AccountBackupVersion,
    ) -> Result<(), AccountBackupAdoptionError> {
        self.save_restore_anchor(identity, version, false)
    }

    pub fn import_restore_anchor(
        &self,
        identity: RestoreDecisionIdentity,
        version: AccountBackupVersion,
    ) -> Result<(), AccountBackupAdoptionError> {
        self.save_restore_anchor(identity, version, true)
    }

    fn save_restore_anchor(
        &self,
        identity: RestoreDecisionIdentity,
        version: AccountBackupVersion,
        imported: bool,
    ) -> Result<(), AccountBackupAdoptionError> {
        let write = crate::durable_write(&self.store.database())?;
        if self.binding(&write, identity.owner, true)?.0 != identity {
            return Err(AccountBackupAdoptionError::Changed);
        }
        {
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let key = identity.anchor_key();
            let old = search
                .get(key.as_slice())?
                .map(|row| decode_version(row.value()))
                .transpose()?;
            if old.is_none_or(|old| version > old) {
                let mut row = Vec::with_capacity(40);
                encode_version(&mut row, version);
                search.insert(key.as_slice(), row.as_slice())?;
                bind_restore(&mut search, identity)?;
            }
            if imported {
                let marker = progress_prefix(identity);
                let existing = search
                    .get(marker.as_slice())?
                    .map(|row| decode_version(row.value()))
                    .transpose()?;
                if existing.is_none() {
                    let mut row = Vec::with_capacity(40);
                    encode_version(&mut row, version);
                    search.insert(marker.as_slice(), row.as_slice())?;
                }
            }
        }
        write.commit()?;
        Ok(())
    }
}

pub(super) fn abandon_progress(
    search: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: RestoreDecisionIdentity,
) -> Result<(), StoreError> {
    let owner = identity.owner;
    let prefix = progress_prefix(identity);
    for key in crate::restore_backup_search::prefixed_keys(search, &prefix)? {
        // Abandon only this attempt's understood rows. Unreadable bytes and
        // future key shapes cannot affect a different nonce.
        let Some(row) = search.get(key.as_slice())? else {
            continue;
        };
        let valid = match key.len() - prefix.len() {
            0 => decode_version(row.value()).is_ok(),
            16 => postcard::take_from_bytes::<InstalledRestoreBackup>(row.value())
                .is_ok_and(|(result, tail)| tail.is_empty() && result.key.owner == owner),
            56 => postcard::take_from_bytes::<(RestoreCopyKey, RestoreBranchState)>(row.value())
                .is_ok_and(|((copy, _), tail)| tail.is_empty() && copy.owner == owner),
            _ => false,
        };
        drop(row);
        if valid {
            search.remove(key.as_slice())?;
        }
    }
    Ok(())
}
