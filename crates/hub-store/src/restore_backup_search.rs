//! #32/#179: the backup search window of a device restored from the recovery words, kept in
//! the store so it commits durably with the rest of the device's state (HUNT-recovery-3).
//!
//! The window row: when the search opened, until when it runs (a closed search keeps its row
//! with an end in the past), whether the person went on without the backup (a fresh start),
//! and whether they chose "Start empty". A row this build cannot read is reported as corrupt;
//! the caller decides what an unknown window means (a restored device that adopted nothing
//! keeps its backups held back).
//!
//! Beside it (owner decision 2026-12-05): the sealed DM-history parts of a backup file picked
//! for a restore, until they are imported, and the restore's history asks -- one "Request
//! history" per restored friend.
use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

mod verified_heads;
pub(crate) use verified_heads::mailbox_anchor;

const KEY: &[u8] = b"window";
const HISTORY_ASKS_KEY: &[u8] = b"history-asks";
const HISTORY_PART_PREFIX: &[u8] = b"history-part/";
/// 0.0.3 review H7: verified copies a friend served during this restore that wait to be merged
/// after the install, keyed by ciphertext hash; additive rows older builds never read.
const FOUND_COPY_PREFIX: &[u8] = b"found-copy/";
/// #65: beside the window, an additive row this build adds; older builds never read it.
const ATTEMPT_KEY: &[u8] = b"attempt";
const WINDOW_REVISION: &[u8] = b"window-revision/1";
const ATTEMPT_BYTES: usize = 10;
const ROW_BYTES: usize = 17;
const SKIPPED: u8 = 1;
const STARTED_EMPTY: u8 = 2;

/// The backup search window of this device's restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RestoreBackupSearchWindow {
    pub opened_ms: u64,
    pub until_ms: u64,
    /// The person went on without the backup: their next backup may replace the old copies
    /// their friends hold (a fresh start).
    pub skipped: bool,
    /// The person chose "Start empty" (#179).
    pub started_empty: bool,
}

impl RestoreBackupSearchWindow {
    fn encode(self) -> [u8; ROW_BYTES] {
        let mut row = [0; ROW_BYTES];
        row[..8].copy_from_slice(&self.opened_ms.to_be_bytes());
        row[8..16].copy_from_slice(&self.until_ms.to_be_bytes());
        row[16] = if self.skipped { SKIPPED } else { 0 }
            | if self.started_empty { STARTED_EMPTY } else { 0 };
        row
    }

    fn decode(row: &[u8]) -> Option<Self> {
        let row = <&[u8; ROW_BYTES]>::try_from(row).ok()?;
        let flags = row[16];
        if flags & !(SKIPPED | STARTED_EMPTY) != 0 {
            return None;
        }
        Some(Self {
            opened_ms: u64::from_be_bytes(row[..8].try_into().ok()?),
            until_ms: u64::from_be_bytes(row[8..16].try_into().ok()?),
            skipped: flags & SKIPPED != 0,
            started_empty: flags & STARTED_EMPTY != 0,
        })
    }
}

/// #65: the source the person chose with the recovery words for this device's restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RestoreAttemptSource {
    /// Another signed-in device brings the account back.
    Device,
    /// A trusted friend's copy.
    Friend,
    /// A backup file.
    File,
    /// "Start empty".
    Empty,
}

impl RestoreAttemptSource {
    fn byte(source: Option<Self>) -> u8 {
        match source {
            None => 0,
            Some(Self::Device) => 1,
            Some(Self::Friend) => 2,
            Some(Self::File) => 3,
            Some(Self::Empty) => 4,
        }
    }

    fn from_byte(byte: u8) -> Option<Option<Self>> {
        Some(match byte {
            0 => None,
            1 => Some(Self::Device),
            2 => Some(Self::Friend),
            3 => Some(Self::File),
            4 => Some(Self::Empty),
            _ => return None,
        })
    }
}

/// #65: what one restore attempt decided, bound to its window by `opened_ms`: the source the
/// person chose, and whether the restore is settled (a sibling converged, a copy installed or
/// the person went on), so no prompt offers itself for it again. Never a fresh start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RestoreAttempt {
    pub opened_ms: u64,
    pub source: Option<RestoreAttemptSource>,
    pub settled: bool,
}

impl RestoreAttempt {
    fn encode(self) -> [u8; ATTEMPT_BYTES] {
        let mut row = [0; ATTEMPT_BYTES];
        row[..8].copy_from_slice(&self.opened_ms.to_be_bytes());
        row[8] = RestoreAttemptSource::byte(self.source);
        row[9] = u8::from(self.settled);
        row
    }

    fn decode(row: &[u8]) -> Option<Self> {
        let row = <&[u8; ATTEMPT_BYTES]>::try_from(row).ok()?;
        Some(Self {
            opened_ms: u64::from_be_bytes(row[..8].try_into().ok()?),
            source: RestoreAttemptSource::from_byte(row[8])?,
            settled: match row[9] {
                0 => false,
                1 => true,
                _ => return None,
            },
        })
    }
}

/// The "Request history" asks one restore owes: one per restored friend, once. `covered`
/// names each friend whose conversation the backup brought back, with the time the backup
/// covers it to; the ask for that friend starts there. `settled` once nothing more is coming
/// from a backup (it installed, or the person went on without one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreHistoryAsks {
    pub armed_at_ms: u64,
    pub settled: bool,
    pub covered: BTreeMap<AccountId, u64>,
    pub asked: BTreeSet<AccountId>,
}

impl RestoreHistoryAsks {
    fn encode(&self) -> Vec<u8> {
        let mut row = Vec::with_capacity(17 + self.covered.len() * 40 + self.asked.len() * 32);
        row.extend_from_slice(&self.armed_at_ms.to_be_bytes());
        row.push(u8::from(self.settled));
        row.extend_from_slice(&(self.covered.len() as u32).to_be_bytes());
        for (account, until_ms) in &self.covered {
            row.extend_from_slice(account.as_bytes());
            row.extend_from_slice(&until_ms.to_be_bytes());
        }
        row.extend_from_slice(&(self.asked.len() as u32).to_be_bytes());
        for account in &self.asked {
            row.extend_from_slice(account.as_bytes());
        }
        row
    }

    fn decode(row: &[u8]) -> Option<Self> {
        fn take<'a>(row: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
            let (head, tail) = row.split_at_checked(length)?;
            *row = tail;
            Some(head)
        }
        fn account(row: &mut &[u8]) -> Option<AccountId> {
            Some(AccountId::from_bytes(take(row, 32)?.try_into().ok()?))
        }
        let mut row = row;
        let armed_at_ms = u64::from_be_bytes(take(&mut row, 8)?.try_into().ok()?);
        let settled = match take(&mut row, 1)?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let covered_len = u32::from_be_bytes(take(&mut row, 4)?.try_into().ok()?) as usize;
        let mut covered = BTreeMap::new();
        for _ in 0..covered_len {
            let peer = account(&mut row)?;
            let until_ms = u64::from_be_bytes(take(&mut row, 8)?.try_into().ok()?);
            covered.insert(peer, until_ms);
        }
        let asked_len = u32::from_be_bytes(take(&mut row, 4)?.try_into().ok()?) as usize;
        let mut asked = BTreeSet::new();
        for _ in 0..asked_len {
            asked.insert(account(&mut row)?);
        }
        (row.is_empty() && covered.len() == covered_len && asked.len() == asked_len).then_some(
            Self {
                armed_at_ms,
                settled,
                covered,
                asked,
            },
        )
    }
}

fn history_part_key(index: u32) -> Vec<u8> {
    let mut key = HISTORY_PART_PREFIX.to_vec();
    key.extend_from_slice(&index.to_be_bytes());
    key
}

fn history_part_keys(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Vec<Vec<u8>>, StoreError> {
    let mut keys = Vec::new();
    for row in table.range(HISTORY_PART_PREFIX..)? {
        let (key, _) = row?;
        if !key.value().starts_with(HISTORY_PART_PREFIX) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    Ok(keys)
}

/// 0.0.3 review H8: an abandoned restore ("Start over") drops the DM-history parts of the file
/// picked for it and its history asks in the abandonment's own write, so they neither import
/// into the next restore of the same words nor stall another account's history pass.
pub(crate) fn abandon_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
    let binding = crate::account_backup_adoption::abandon_decision(write, &mut table)?;
    if let Some(identity) = binding {
        verified_heads::abandon_in_write(&mut table, identity)?;
    }
    let mut indexed = std::collections::HashSet::new();
    let members = b"restore-member/1/".as_slice();
    let prefix_len = members.len() + b"decision-anchor/2/".len() + 32 + 32 + 4 + 32;
    for index in prefixed_keys(&table, members)? {
        if let Some(key) = index.get(prefix_len..) {
            indexed.insert(key.to_vec());
        }
        let Some(identity) = binding else { continue };
        let prefix = member_prefix(identity);
        if !index.starts_with(&prefix) {
            continue;
        }
        let key = &index[prefix.len()..];
        let owned = match (table.get(index.as_slice())?, table.get(key)?) {
            (Some(expected), Some(row))
                if expected.value() == blake3::hash(row.value()).as_bytes() =>
            {
                if let Some(hash) = key.strip_prefix(FOUND_COPY_PREFIX) {
                    hub_crypto::account_backup::verify_account_backup(row.value(), identity.owner)
                        .is_ok_and(|copy| {
                            copy.envelope().unsigned.ciphertext_hash.as_slice() == hash
                        })
                } else if key == KEY {
                    RestoreBackupSearchWindow::decode(row.value()).is_some()
                } else if key == ATTEMPT_KEY {
                    RestoreAttempt::decode(row.value()).is_some()
                } else if key == HISTORY_ASKS_KEY {
                    RestoreHistoryAsks::decode(row.value()).is_some()
                } else {
                    key.strip_prefix(HISTORY_PART_PREFIX)
                        .is_some_and(|i| i.len() == 4)
                }
            }
            _ => false,
        };
        if owned {
            table.remove(key)?;
        }
        table.remove(index.as_slice())?;
    }
    // 0.0.3 has one pending words restore and no per-row indices. An upgrade can
    // also add a binding before rewriting all of the legacy rows.
    for key in history_part_keys(&table)? {
        if key.len() == HISTORY_PART_PREFIX.len() + 4 && !indexed.contains(&key) {
            table.remove(key.as_slice())?;
        }
    }
    if !indexed.contains(HISTORY_ASKS_KEY)
        && table
            .get(HISTORY_ASKS_KEY)?
            .is_some_and(|row| RestoreHistoryAsks::decode(row.value()).is_some())
    {
        table.remove(HISTORY_ASKS_KEY)?;
    }
    for key in prefixed_keys(&table, FOUND_COPY_PREFIX)? {
        if indexed.contains(&key) {
            continue;
        }
        let Some(row) = table.get(key.as_slice())? else {
            continue;
        };
        let Ok(parts) = hub_core::account_backup::decode_account_backup(row.value()) else {
            continue;
        };
        let owner = parts.envelope.unsigned.metadata.owner;
        if binding.is_some_and(|identity| identity.owner != owner)
            || !hub_crypto::account_backup::verify_account_backup(row.value(), owner).is_ok_and(
                |copy| {
                    copy.envelope().unsigned.ciphertext_hash.as_slice()
                        == &key[FOUND_COPY_PREFIX.len()..]
                },
            )
        {
            continue;
        }
        drop(row);
        if binding.is_some() {
            table.remove(key.as_slice())?;
        } else {
            // The old singleton has no owner field. Preserve the verified bytes
            // outside the next restore's live queue when ownership is uncertain.
            isolate(&mut table, &key)?;
        }
    }
    Ok(())
}

pub(crate) fn archive_key(key: &[u8], bytes: &[u8]) -> Vec<u8> {
    [
        b"isolated-restore/1/".as_slice(),
        key,
        blake3::hash(bytes).as_bytes(),
    ]
    .concat()
}

/// A repair can replace a damaged singleton only after retaining its original bytes.
pub(crate) fn isolate(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<(), StoreError> {
    let removed = table.remove(key)?.map(|row| row.value().to_vec());
    if let Some(bytes) = removed {
        let archive = archive_key(key, &bytes);
        table.insert(archive.as_slice(), bytes.as_slice())?;
    }
    Ok(())
}

fn member_prefix(identity: crate::RestoreDecisionIdentity) -> Vec<u8> {
    [b"restore-member/1/".as_slice(), &identity.anchor_key()].concat()
}

pub(crate) fn window_revision(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<u64, StoreError> {
    let Some(row) = table.get(WINDOW_REVISION)? else {
        return Ok(0);
    };
    Ok(u64::from_be_bytes(row.value().try_into().map_err(
        |_| StoreError::Corrupt("restore window revision"),
    )?))
}

fn put_search_row(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    pending: Option<crate::RestoreDecisionIdentity>,
    key: &[u8],
    value: &[u8],
) -> Result<(), StoreError> {
    if let Some(identity) = pending {
        let index = [member_prefix(identity).as_slice(), key].concat();
        table.insert(index.as_slice(), blake3::hash(value).as_bytes().as_slice())?;
    }
    table.insert(key, value)?;
    Ok(())
}

pub(crate) fn checked_window(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Option<RestoreBackupSearchWindow>, StoreError> {
    table
        .get(KEY)?
        .map(|row| {
            RestoreBackupSearchWindow::decode(row.value())
                .ok_or(StoreError::Corrupt("restore backup search window"))
        })
        .transpose()
}

pub(crate) fn window_and_attempt(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(Option<RestoreBackupSearchWindow>, Option<RestoreAttempt>), StoreError> {
    let window = checked_window(table)?;
    let attempt = table
        .get(ATTEMPT_KEY)?
        .map(|row| {
            RestoreAttempt::decode(row.value()).ok_or(StoreError::Corrupt("restore attempt"))
        })
        .transpose()?;
    let current =
        attempt.filter(|attempt| window.is_some_and(|w| w.opened_ms == attempt.opened_ms));
    Ok((window, current))
}

pub(crate) fn keep_found_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    ciphertext_hash: [u8; 32],
    blob: &[u8],
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
    let key = found_copy_key(&ciphertext_hash);
    if let Some(saved) = table.get(key.as_slice())? {
        return if saved.value() == blob {
            Ok(())
        } else {
            Err(StoreError::IdentityInitConflict)
        };
    }
    let pending = crate::account_backup_adoption::bind_pending(store, &mut table)?;
    put_search_row(&mut table, pending, &key, blob)
}

fn decision_history_prefix(key: &[u8]) -> Vec<u8> {
    [b"decision-history/1/".as_slice(), key].concat()
}

pub(crate) fn stage_decision_history(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
    parts: &[Vec<u8>],
) -> Result<(), StoreError> {
    let mut part_key = decision_history_prefix(key);
    let prefix_len = part_key.len();
    for (index, part) in parts.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| StoreError::Corrupt("history part"))?;
        part_key.truncate(prefix_len);
        part_key.extend_from_slice(&index.to_be_bytes());
        table.insert(part_key.as_slice(), part.as_slice())?;
    }
    Ok(())
}

pub(crate) fn decision_history(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Vec<Vec<u8>>, StoreError> {
    let prefix = decision_history_prefix(key);
    let mut parts = Vec::new();
    for row in table.range(prefix.as_slice()..)? {
        let (key, part) = row?;
        let Some(index) = key.value().strip_prefix(prefix.as_slice()) else {
            break;
        };
        if index != (parts.len() as u32).to_be_bytes() {
            return Err(StoreError::Corrupt("reviewed history order"));
        }
        parts.push(part.value().to_vec());
    }
    Ok(parts)
}

pub(crate) fn remove_decision(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
    owner: AccountId,
) -> Result<(), StoreError> {
    let prefix = [b"decision/2/".as_slice(), owner.as_bytes()].concat();
    if !key.starts_with(&prefix) || key.len() != prefix.len() + 32 + 4 + 32 + 8 + 1 + 32 + 16 {
        return Err(StoreError::Corrupt("active backup decision"));
    }
    for key in prefixed_keys(table, &decision_history_prefix(key))? {
        table.remove(key.as_slice())?;
    }
    table.remove(key)?;
    Ok(())
}

/// Claim the reviewed source at begin so a concurrent settle carries it forward.
/// Keep the singleton and its abandonment index in the same writer.
pub(crate) fn record_decision_attempt(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: crate::RestoreDecisionIdentity,
    opened_ms: u64,
    source: RestoreAttemptSource,
    settled: bool,
) -> Result<(), StoreError> {
    let attempt = RestoreAttempt {
        opened_ms,
        source: Some(source),
        settled,
    };
    put_search_row(table, Some(identity), ATTEMPT_KEY, &attempt.encode())
}

pub(crate) fn settle_decision_attempt(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: crate::RestoreDecisionIdentity,
    expected: RestoreBackupSearchWindow,
    source: RestoreAttemptSource,
) -> Result<bool, StoreError> {
    let (window, attempt) = window_and_attempt(table)?;
    // Closing the window or continuing in the background never revokes a begun
    // installation. Only a search offer confirmed *after* Skip can have
    // expected.skipped set. A change since review still rejects settlement.
    if window.is_none_or(|w| w.opened_ms != expected.opened_ms || w.skipped != expected.skipped)
        || attempt.is_some_and(|a| {
            a.source.is_some_and(|s| s != source) || (a.settled && a.source.is_none())
        })
    {
        return Ok(false);
    }
    if attempt.is_none() && table.get(ATTEMPT_KEY)?.is_some() {
        // A different opened_ms was written after this installation began.
        return Ok(false);
    }
    record_decision_attempt(table, identity, expected.opened_ms, source, true)?;
    Ok(true)
}

pub(crate) fn prefixed_keys(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
) -> Result<Vec<Vec<u8>>, StoreError> {
    let mut keys = Vec::new();
    for row in table.range(prefix..)? {
        let (key, _) = row?;
        if !key.value().starts_with(prefix) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    Ok(keys)
}

/// A found copy waiting for its merge: its ciphertext hash and the file.
pub type FoundRestoreCopy = ([u8; 32], Vec<u8>);

pub(crate) fn forget_found_index(
    search: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: crate::RestoreDecisionIdentity,
    key: &[u8],
) -> Result<(), StoreError> {
    let index = [member_prefix(identity).as_slice(), key].concat();
    search.remove(index.as_slice())?;
    Ok(())
}

pub(crate) fn found_copy_key(ciphertext_hash: &[u8; 32]) -> Vec<u8> {
    [FOUND_COPY_PREFIX, ciphertext_hash.as_slice()].concat()
}

impl Store {
    /// This device's restore backup search window; `None` when none was ever opened.
    pub fn restore_backup_search_window(
        &self,
    ) -> Result<Option<RestoreBackupSearchWindow>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(KEY)? else {
            return Ok(None);
        };
        RestoreBackupSearchWindow::decode(row.value())
            .map(Some)
            .ok_or(StoreError::Corrupt("restore backup search window"))
    }

    /// Replaces the window in one durable write.
    pub fn write_restore_backup_search_window(
        &self,
        window: RestoreBackupSearchWindow,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let previous = match checked_window(&table) {
                Err(StoreError::Corrupt(_)) => {
                    isolate(&mut table, KEY)?;
                    None
                }
                other => other?,
            };
            if previous.is_some_and(|old| old.opened_ms == window.opened_ms && old.skipped)
                && !window.skipped
            {
                return Err(StoreError::IdentityInitConflict);
            }
            if window.skipped && !previous.is_some_and(|old| old.skipped) {
                if table
                    .get(ATTEMPT_KEY)?
                    .and_then(|row| RestoreAttempt::decode(row.value()))
                    .is_some_and(|attempt| attempt.opened_ms == window.opened_ms && attempt.settled)
                {
                    return Err(StoreError::IdentityInitConflict);
                }
                let owner = crate::identity_init::current_identity_marker(self)?
                    .map(|identity| identity.account_id())
                    .or(self
                        .pending_account_restore()?
                        .map(|pending| pending.account_id));
                if let Some(owner) = owner {
                    let adoptions = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
                    if let Some(row) = adoptions.get(owner.as_bytes().as_slice())?
                        && crate::account_backup_adoption::begun_row(owner, row.value())?
                    {
                        return Err(StoreError::IdentityInitConflict);
                    }
                }
            }
            let pending = crate::account_backup_adoption::bind_pending(self, &mut table)?;
            if previous.is_none_or(|old| old.opened_ms != window.opened_ms) {
                let revision = window_revision(&table)?
                    .checked_add(1)
                    .ok_or(StoreError::IdentityInitConflict)?;
                table.insert(WINDOW_REVISION, revision.to_be_bytes().as_slice())?;
            }
            put_search_row(&mut table, pending, KEY, &window.encode())?;
        }
        write.commit()?;
        Ok(())
    }

    /// #65: this device's restore attempt; `None` when none was noted.
    pub fn restore_attempt(&self) -> Result<Option<RestoreAttempt>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(ATTEMPT_KEY)? else {
            return Ok(None);
        };
        RestoreAttempt::decode(row.value())
            .map(Some)
            .ok_or(StoreError::Corrupt("restore attempt"))
    }

    /// #65: replaces the restore attempt in one durable write.
    pub fn write_restore_attempt(&self, attempt: RestoreAttempt) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if table
                .get(ATTEMPT_KEY)?
                .is_some_and(|row| RestoreAttempt::decode(row.value()).is_none())
            {
                isolate(&mut table, ATTEMPT_KEY)?;
            }
            let pending = crate::account_backup_adoption::bind_pending(self, &mut table)?;
            put_search_row(&mut table, pending, ATTEMPT_KEY, &attempt.encode())?;
        }
        write.commit()?;
        Ok(())
    }

    /// The restore's history asks; `None` when no restore armed them.
    pub fn restore_history_asks(&self) -> Result<Option<RestoreHistoryAsks>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(HISTORY_ASKS_KEY)? else {
            return Ok(None);
        };
        RestoreHistoryAsks::decode(row.value())
            .map(Some)
            .ok_or(StoreError::Corrupt("restore history asks"))
    }

    /// Replaces the restore's history asks in one durable write.
    pub fn write_restore_history_asks(&self, asks: &RestoreHistoryAsks) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let pending = crate::account_backup_adoption::bind_pending(self, &mut table)?;
            put_search_row(&mut table, pending, HISTORY_ASKS_KEY, &asks.encode())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Keeps `parts` -- the sealed history parts of the backup file picked last, in file order
    /// -- in place of any kept before, in one durable write.
    pub fn stage_backup_history(&self, parts: &[Vec<u8>]) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            for key in history_part_keys(&table)? {
                table.remove(key.as_slice())?;
            }
            let pending = crate::account_backup_adoption::bind_pending(self, &mut table)?;
            for (index, part) in parts.iter().enumerate() {
                let index =
                    u32::try_from(index).map_err(|_| StoreError::Corrupt("history part"))?;
                put_search_row(&mut table, pending, &history_part_key(index), part)?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// The kept history parts, in file order.
    pub fn staged_backup_history(&self) -> Result<Vec<Vec<u8>>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let mut parts = Vec::new();
        for key in history_part_keys(&table)? {
            if let Some(part) = table.get(key.as_slice())? {
                parts.push(part.value().to_vec());
            }
        }
        Ok(parts)
    }

    /// Drops the kept history parts when they are still exactly the parts whose BLAKE3 hashes
    /// `expected` lists, in order: an import never drops parts picked while it ran. Whether
    /// they were dropped.
    pub fn clear_staged_backup_history_if(
        &self,
        expected: &[[u8; 32]],
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let cleared = {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let keys = history_part_keys(&table)?;
            let mut same = keys.len() == expected.len();
            for (key, hash) in keys.iter().zip(expected) {
                same &= table
                    .get(key.as_slice())?
                    .is_some_and(|part| blake3::hash(part.value()).as_bytes() == hash);
            }
            if same {
                for key in keys {
                    table.remove(key.as_slice())?;
                }
            }
            same
        };
        write.commit()?;
        Ok(cleared)
    }

    /// H7: keeps a verified copy a friend served during this restore until it is merged, in
    /// one durable write, so a kill between receiving it and merging it loses nothing.
    pub fn keep_found_restore_copy(
        &self,
        ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        keep_found_in_write(self, &write, ciphertext_hash, blob)?;
        write.commit()?;
        Ok(())
    }

    /// A verified same-version conflict is evidence, never a candidate for merge.
    /// Use a distinct archive key so abandoning an unbound 0.0.3 found row
    /// cannot blacklist a subsequent legitimate receive.
    pub fn isolate_restore_conflict(
        &self,
        ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        let key = archive_key(&ciphertext_hash, blob);
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            if let Some(saved) = table.get(key.as_slice())? {
                return if saved.value() == blob {
                    Ok(())
                } else {
                    Err(StoreError::IdentityInitConflict)
                };
            }
            table.insert(key.as_slice(), blob)?;
        }
        write.commit()?;
        Ok(())
    }

    /// Keep a known conflict isolated even once the signed floor has advanced.
    pub fn has_isolated_restore_copy(
        &self,
        ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let key = archive_key(&ciphertext_hash, blob);
        match table.get(key.as_slice())? {
            None => Ok(false),
            Some(row) if row.value() == blob => Ok(true),
            Some(_) => Err(StoreError::Corrupt("isolated restore copy")),
        }
    }

    /// Snapshot only identifiers. Recovery reads one encrypted file at a time.
    pub fn found_restore_hashes(&self) -> Result<Vec<[u8; 32]>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let mut hashes = Vec::new();
        for row in table.range(FOUND_COPY_PREFIX..)? {
            let (key, _) = row?;
            let Some(hash) = key.value().strip_prefix(FOUND_COPY_PREFIX) else {
                break;
            };
            if let Ok(hash) = hash.try_into() {
                hashes.push(hash);
            }
        }
        Ok(hashes)
    }

    pub fn found_restore_copy(&self, hash: [u8; 32]) -> Result<Option<Vec<u8>>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(table
            .get(found_copy_key(&hash).as_slice())?
            .map(|blob| blob.value().to_vec()))
    }

    /// The found copies that wait to be merged, by ciphertext hash.
    pub fn found_restore_copies(&self) -> Result<Vec<FoundRestoreCopy>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let mut copies = Vec::new();
        for key in prefixed_keys(&table, FOUND_COPY_PREFIX)? {
            let Some(hash) = key
                .get(FOUND_COPY_PREFIX.len()..)
                .and_then(|hash| <[u8; 32]>::try_from(hash).ok())
            else {
                continue;
            };
            if let Some(blob) = table.get(key.as_slice())? {
                copies.push((hash, blob.value().to_vec()));
            }
        }
        Ok(copies)
    }

    /// Drops the found copy `ciphertext_hash` once its merge was recorded (or it can never be).
    pub fn drop_found_restore_copy(&self, ciphertext_hash: [u8; 32]) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)?
            .remove(found_copy_key(&ciphertext_hash).as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Whether any found copy waits to be merged.
    pub fn has_found_restore_copies(&self) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let first = table.range(FOUND_COPY_PREFIX..)?.next().transpose()?;
        Ok(first.is_some_and(|(key, _)| key.value().starts_with(FOUND_COPY_PREFIX)))
    }

    /// Whether any history part waits for its import.
    pub fn has_staged_backup_history(&self) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(!history_part_keys(&table)?.is_empty())
    }

    /// Test-only: writes `row` as the window, torn or not.
    #[cfg(any(test, feature = "test-support"))]
    pub fn write_raw_restore_backup_search_window(&self, row: &[u8]) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)?
            .insert(KEY, row)?;
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_asks_and_parts_round_trip_beside_the_window() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.restore_history_asks().unwrap(), None);
        let asks = RestoreHistoryAsks {
            armed_at_ms: 7,
            settled: true,
            covered: [(AccountId::from_bytes([1; 32]), 11)].into_iter().collect(),
            asked: [AccountId::from_bytes([2; 32])].into_iter().collect(),
        };
        store.write_restore_history_asks(&asks).unwrap();
        assert_eq!(store.restore_history_asks().unwrap(), Some(asks));
        store
            .stage_backup_history(&[vec![1], vec![2, 2], vec![3]])
            .unwrap();
        store.stage_backup_history(&[vec![4], vec![5]]).unwrap();
        assert_eq!(
            store.staged_backup_history().unwrap(),
            vec![vec![4], vec![5]],
            "a new pick replaces every part kept before"
        );
        assert_eq!(store.restore_backup_search_window().unwrap(), None);
        store.stage_backup_history(&[]).unwrap();
        assert!(!store.has_staged_backup_history().unwrap());
    }

    /// H7: found copies survive a reopen beside the window and its history parts, and each
    /// goes alone once merged.
    #[test]
    fn found_restore_copies_survive_a_reopen_and_go_one_by_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.stage_backup_history(&[vec![9]]).unwrap();
        store.keep_found_restore_copy([1; 32], &[1, 1]).unwrap();
        store.keep_found_restore_copy([2; 32], &[2, 2]).unwrap();
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            store.found_restore_copies().unwrap(),
            vec![([1; 32], vec![1, 1]), ([2; 32], vec![2, 2])]
        );
        assert_eq!(store.staged_backup_history().unwrap(), vec![vec![9]]);
        store.drop_found_restore_copy([1; 32]).unwrap();
        assert_eq!(
            store.found_restore_copies().unwrap(),
            vec![([2; 32], vec![2, 2])]
        );
        assert!(store.has_found_restore_copies().unwrap());
        store.drop_found_restore_copy([2; 32]).unwrap();
        assert!(!store.has_found_restore_copies().unwrap());
    }

    /// #65: the attempt is an additive row beside the window: it round-trips, leaves the
    /// window's own row as it was, and a torn row is corrupt, not absent.
    #[test]
    fn the_restore_attempt_round_trips_beside_an_unchanged_window() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let window = RestoreBackupSearchWindow {
            opened_ms: 5,
            until_ms: 9,
            skipped: false,
            started_empty: false,
        };
        store.write_restore_backup_search_window(window).unwrap();
        assert_eq!(
            store.restore_attempt().unwrap(),
            None,
            "absent in older data"
        );
        for source in [
            None,
            Some(RestoreAttemptSource::Device),
            Some(RestoreAttemptSource::Friend),
            Some(RestoreAttemptSource::File),
            Some(RestoreAttemptSource::Empty),
        ] {
            let attempt = RestoreAttempt {
                opened_ms: 5,
                source,
                settled: source.is_some(),
            };
            store.write_restore_attempt(attempt).unwrap();
            assert_eq!(store.restore_attempt().unwrap(), Some(attempt));
        }
        assert_eq!(store.restore_backup_search_window().unwrap(), Some(window));
        let write = crate::durable_write(&store.database()).unwrap();
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)
            .unwrap()
            .insert(ATTEMPT_KEY, [0_u8; 9].as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.restore_attempt(),
            Err(StoreError::Corrupt(_))
        ));
        assert_eq!(store.restore_backup_search_window().unwrap(), Some(window));
    }

    #[test]
    fn the_window_round_trips_and_a_torn_row_is_corrupt_not_absent() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.restore_backup_search_window().unwrap(), None);
        let window = RestoreBackupSearchWindow {
            opened_ms: 5,
            until_ms: 9,
            skipped: true,
            started_empty: true,
        };
        store.write_restore_backup_search_window(window).unwrap();
        assert_eq!(store.restore_backup_search_window().unwrap(), Some(window));
        // A row of the wrong length (the old 16-byte layout included) or with unknown flags is
        // no window at all: the caller must not read it as a closed search.
        let mut unknown_flag = [0_u8; 17];
        unknown_flag[16] = 4;
        for row in [&[0_u8; 16][..], &[0_u8; 18][..], &unknown_flag[..]] {
            store.write_raw_restore_backup_search_window(row).unwrap();
            assert!(matches!(
                store.restore_backup_search_window(),
                Err(StoreError::Corrupt(_))
            ));
        }
    }
}
