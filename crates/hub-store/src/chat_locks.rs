//! #173: the device-local chat lock. One row per locked DM or group, plus one settings row per
//! account: whether the Locked chats entry is hidden and, when a secret code is set, its salted
//! hash. Nothing here is account-core data: the rows are never backed up, exported, paired or
//! synced, and an account wipe removes them with the rest of the data directory.
//!
//! The tables belong to the host because the host gates commands and decides Android's background
//! notifications from them; a renderer-owned list could be edited by the page. A table that cannot
//! be read reads as "nothing locked" (and the default settings): startup must always work, and the
//! threat model is a person looking at the screen, not a file attacker.

use std::collections::BTreeSet;

use hub_core::ids::{AccountId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const TARGET_KEY_BYTES: usize = AccountId::BYTE_LEN + 1 + RoomId::BYTE_LEN;
const TARGET_KIND_DM: u8 = 1;
const TARGET_KIND_ROOM: u8 = 2;

const SETTINGS_VERSION: u16 = 1;
const SETTINGS_BODY_BYTES: usize = 2 + 1 + 1 + 16 + 32;
const SETTINGS_CHECKSUM_BYTES: usize = 32;
const SETTINGS_RECORD_BYTES: usize = SETTINGS_BODY_BYTES + SETTINGS_CHECKSUM_BYTES;
const SETTINGS_CHECKSUM_CONTEXT: &str = "hub.chat-lock-settings.v1";
const SETTINGS_FLAG_ENTRY_HIDDEN: u8 = 1;

const ATTEMPTS_VERSION: u16 = 1;
const ATTEMPTS_BODY_BYTES: usize = 2 + 4 + 8 + 8;
const ATTEMPTS_RECORD_BYTES: usize = ATTEMPTS_BODY_BYTES + 32;
const ATTEMPTS_CHECKSUM_CONTEXT: &str = "hub.chat-lock-attempts.v1";

/// Whether a locked target is a DM or a room (a group's id is its room id).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChatLockKind {
    Dm,
    Room,
}

impl ChatLockKind {
    const fn code(self) -> u8 {
        match self {
            Self::Dm => TARGET_KIND_DM,
            Self::Room => TARGET_KIND_ROOM,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            TARGET_KIND_DM => Some(Self::Dm),
            TARGET_KIND_ROOM => Some(Self::Room),
            _ => None,
        }
    }
}

/// The chat a lock names: a DM account or a room id (a group is a room of kind `GROUP`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChatLockTarget {
    kind: ChatLockKind,
    id: [u8; 32],
}

impl ChatLockTarget {
    #[must_use]
    pub const fn dm(account_id: AccountId) -> Self {
        Self {
            kind: ChatLockKind::Dm,
            id: *account_id.as_bytes(),
        }
    }

    #[must_use]
    pub const fn room(room_id: RoomId) -> Self {
        Self {
            kind: ChatLockKind::Room,
            id: *room_id.as_bytes(),
        }
    }

    #[must_use]
    pub const fn kind(self) -> ChatLockKind {
        self.kind
    }

    #[must_use]
    pub const fn id(self) -> [u8; 32] {
        self.id
    }

    fn key(self, account_id: AccountId) -> [u8; TARGET_KEY_BYTES] {
        let mut key = [0_u8; TARGET_KEY_BYTES];
        key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
        key[AccountId::BYTE_LEN] = self.kind.code();
        key[AccountId::BYTE_LEN + 1..].copy_from_slice(&self.id);
        key
    }

    fn from_key(key: &[u8]) -> Option<(AccountId, Self)> {
        if key.len() != TARGET_KEY_BYTES {
            return None;
        }
        let account = AccountId::from_bytes(key[..AccountId::BYTE_LEN].try_into().ok()?);
        let kind = ChatLockKind::from_code(key[AccountId::BYTE_LEN])?;
        let id = key[AccountId::BYTE_LEN + 1..].try_into().ok()?;
        Some((account, Self { kind, id }))
    }
}

/// A secret code's salted Argon2id hash. The code itself is never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatLockCode {
    pub salt: [u8; 16],
    pub hash: [u8; 32],
}

/// An account's chat-lock settings: whether the Locked chats entry is hidden, and its secret code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChatLockSettings {
    pub entry_hidden: bool,
    pub code: Option<ChatLockCode>,
}

/// The durable secret-code attempt throttle of one account. It survives a restart so killing the
/// app cannot clear a lockout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChatLockAttempts {
    pub wrong: u32,
    pub last_wrong_ms: u64,
    pub blocked_until_ms: u64,
}

impl ChatLockAttempts {
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.wrong == 0 && self.last_wrong_ms == 0 && self.blocked_until_ms == 0
    }
}

/// The chat-lock rows of one account.
pub struct ChatLockRepository<'store> {
    store: &'store Store,
}

impl Store {
    #[must_use]
    pub fn chat_locks(&self) -> ChatLockRepository<'_> {
        ChatLockRepository { store: self }
    }
}

impl ChatLockRepository<'_> {
    /// Every locked target of `account_id` with when it was locked, in target order. An
    /// unreadable table reads as nothing locked.
    pub fn list(&self, account_id: AccountId) -> Vec<(ChatLockTarget, u64)> {
        self.try_list(account_id).unwrap_or_default()
    }

    /// The locked targets of `account_id` as a set, with an unreadable table reported as an
    /// error so a loaded set is never replaced by a failed read.
    pub fn try_targets(
        &self,
        account_id: AccountId,
    ) -> Result<BTreeSet<ChatLockTarget>, StoreError> {
        Ok(self
            .try_list(account_id)?
            .into_iter()
            .map(|(target, _)| target)
            .collect())
    }

    /// Locks `target` at `locked_at_ms`, replacing an earlier lock's time.
    pub fn lock(
        &self,
        account_id: AccountId,
        target: ChatLockTarget,
        locked_at_ms: u64,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CHAT_LOCKS)?;
            table.insert(target.key(account_id).as_slice(), locked_at_ms)?;
        }
        write.commit()?;
        Ok(())
    }

    /// Unlocks `target`; a target that was not locked is a no-op.
    pub fn unlock(&self, account_id: AccountId, target: ChatLockTarget) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CHAT_LOCKS)?;
            table.remove(target.key(account_id).as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Drops the account's rows for targets `keep` no longer holds, in one transaction. The
    /// caller names the chats that still exist.
    pub fn retain(
        &self,
        account_id: AccountId,
        keep: &BTreeSet<ChatLockTarget>,
    ) -> Result<usize, StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut removed = 0_usize;
        {
            let mut table = write.open_table(schema::CHAT_LOCKS)?;
            let stale: Vec<[u8; TARGET_KEY_BYTES]> = table
                .iter()?
                .filter_map(Result::ok)
                .filter_map(|(key, _)| {
                    let (account, target) = ChatLockTarget::from_key(key.value())?;
                    (account == account_id && !keep.contains(&target))
                        .then(|| key.value().try_into().ok())
                        .flatten()
                })
                .collect();
            for key in stale {
                table.remove(key.as_slice())?;
                removed += 1;
            }
        }
        write.commit()?;
        Ok(removed)
    }

    /// The account's settings for display; a damaged or absent row reads as the defaults.
    /// Guard and unlock paths use [`Self::try_settings`], which reports a newer row instead of
    /// turning it into defaults.
    pub fn settings(&self, account_id: AccountId) -> ChatLockSettings {
        self.try_settings(account_id).unwrap_or_default()
    }

    /// The account's settings, with an absent row as the defaults. A row from a newer app is
    /// [`StoreError::NeedsNewerApp`], never the defaults: a future layout must not unlock chats
    /// or drop a code this build does not know.
    pub fn try_settings(&self, account_id: AccountId) -> Result<ChatLockSettings, StoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CHAT_LOCK_SETTINGS)?;
        match table.get(account_id.as_bytes().as_slice())? {
            Some(value) => match decode_settings(value.value()) {
                SettingsDecode::Current(settings) => Ok(settings),
                SettingsDecode::Newer => Err(StoreError::NeedsNewerApp("the chat-lock settings")),
                SettingsDecode::Corrupt => Ok(ChatLockSettings::default()),
            },
            None => Ok(ChatLockSettings::default()),
        }
    }

    /// Replaces the account's settings. A row from a newer app refuses the write instead of
    /// being overwritten with this build's layout.
    pub fn set_settings(
        &self,
        account_id: AccountId,
        settings: ChatLockSettings,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CHAT_LOCK_SETTINGS)?;
            if table
                .get(account_id.as_bytes().as_slice())?
                .is_some_and(|value| {
                    matches!(decode_settings(value.value()), SettingsDecode::Newer)
                })
            {
                return Err(StoreError::NeedsNewerApp("the chat-lock settings"));
            }
            table.insert(
                account_id.as_bytes().as_slice(),
                encode_settings(settings).as_slice(),
            )?;
        }
        write.commit()?;
        Ok(())
    }

    /// The account's durable code-attempt throttle; an absent or damaged row is no attempts.
    pub fn attempts(&self, account_id: AccountId) -> Result<ChatLockAttempts, StoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CHAT_LOCK_ATTEMPTS)?;
        Ok(table
            .get(account_id.as_bytes().as_slice())?
            .and_then(|value| decode_attempts(value.value()))
            .unwrap_or_default())
    }

    /// Replaces the account's durable code-attempt throttle; an empty one removes the row.
    pub fn set_attempts(
        &self,
        account_id: AccountId,
        attempts: ChatLockAttempts,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CHAT_LOCK_ATTEMPTS)?;
            if attempts.is_empty() {
                table.remove(account_id.as_bytes().as_slice())?;
            } else {
                table.insert(
                    account_id.as_bytes().as_slice(),
                    encode_attempts(attempts).as_slice(),
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }

    fn try_list(&self, account_id: AccountId) -> Result<Vec<(ChatLockTarget, u64)>, StoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CHAT_LOCKS)?;
        let mut rows = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let Some((account, target)) = ChatLockTarget::from_key(key.value()) else {
                continue;
            };
            if account == account_id {
                rows.push((target, value.value()));
            }
        }
        rows.sort_by_key(|(target, _)| *target);
        Ok(rows)
    }
}

fn encode_attempts(attempts: ChatLockAttempts) -> [u8; ATTEMPTS_RECORD_BYTES] {
    let mut encoded = [0_u8; ATTEMPTS_RECORD_BYTES];
    encoded[0..2].copy_from_slice(&ATTEMPTS_VERSION.to_be_bytes());
    encoded[2..6].copy_from_slice(&attempts.wrong.to_be_bytes());
    encoded[6..14].copy_from_slice(&attempts.last_wrong_ms.to_be_bytes());
    encoded[14..22].copy_from_slice(&attempts.blocked_until_ms.to_be_bytes());
    let checksum = blake3::derive_key(ATTEMPTS_CHECKSUM_CONTEXT, &encoded[..ATTEMPTS_BODY_BYTES]);
    encoded[ATTEMPTS_BODY_BYTES..].copy_from_slice(&checksum);
    encoded
}

fn decode_attempts(bytes: &[u8]) -> Option<ChatLockAttempts> {
    if bytes.len() != ATTEMPTS_RECORD_BYTES {
        return None;
    }
    if blake3::derive_key(ATTEMPTS_CHECKSUM_CONTEXT, &bytes[..ATTEMPTS_BODY_BYTES]).as_slice()
        != &bytes[ATTEMPTS_BODY_BYTES..]
    {
        return None;
    }
    (u16::from_be_bytes(bytes[0..2].try_into().ok()?) == ATTEMPTS_VERSION).then(|| {
        ChatLockAttempts {
            wrong: u32::from_be_bytes(bytes[2..6].try_into().unwrap()),
            last_wrong_ms: u64::from_be_bytes(bytes[6..14].try_into().unwrap()),
            blocked_until_ms: u64::from_be_bytes(bytes[14..22].try_into().unwrap()),
        }
    })
}

fn encode_settings(settings: ChatLockSettings) -> [u8; SETTINGS_RECORD_BYTES] {
    let mut encoded = [0_u8; SETTINGS_RECORD_BYTES];
    encoded[0..2].copy_from_slice(&SETTINGS_VERSION.to_be_bytes());
    encoded[2] = if settings.entry_hidden {
        SETTINGS_FLAG_ENTRY_HIDDEN
    } else {
        0
    };
    encoded[3] = u8::from(settings.code.is_some());
    if let Some(code) = settings.code {
        encoded[4..20].copy_from_slice(&code.salt);
        encoded[20..52].copy_from_slice(&code.hash);
    }
    let checksum = blake3::derive_key(SETTINGS_CHECKSUM_CONTEXT, &encoded[..SETTINGS_BODY_BYTES]);
    encoded[SETTINGS_BODY_BYTES..].copy_from_slice(&checksum);
    encoded
}

enum SettingsDecode {
    Current(ChatLockSettings),
    /// A version this build does not read: good data from a newer app.
    Newer,
    Corrupt,
}

fn decode_settings(bytes: &[u8]) -> SettingsDecode {
    // A newer layout may be longer or checksum its own way: its version decides before this
    // build's layout checks run.
    if let Some(version) = bytes.get(..2) {
        let version = u16::from_be_bytes([version[0], version[1]]);
        if version > SETTINGS_VERSION {
            return SettingsDecode::Newer;
        }
    }
    if bytes.len() != SETTINGS_RECORD_BYTES {
        return SettingsDecode::Corrupt;
    }
    if blake3::derive_key(SETTINGS_CHECKSUM_CONTEXT, &bytes[..SETTINGS_BODY_BYTES]).as_slice()
        != &bytes[SETTINGS_BODY_BYTES..]
    {
        return SettingsDecode::Corrupt;
    }
    let Ok(version) = bytes[0..2].try_into().map(u16::from_be_bytes) else {
        return SettingsDecode::Corrupt;
    };
    if version != SETTINGS_VERSION {
        return SettingsDecode::Corrupt;
    }
    let flags = bytes[2];
    if flags & !SETTINGS_FLAG_ENTRY_HIDDEN != 0 {
        return SettingsDecode::Corrupt;
    }
    let code = match bytes[3] {
        0 => None,
        1 => {
            let Ok(salt) = bytes[4..20].try_into() else {
                return SettingsDecode::Corrupt;
            };
            let Ok(hash) = bytes[20..52].try_into() else {
                return SettingsDecode::Corrupt;
            };
            Some(ChatLockCode { salt, hash })
        }
        _ => return SettingsDecode::Corrupt,
    };
    SettingsDecode::Current(ChatLockSettings {
        entry_hidden: flags & SETTINGS_FLAG_ENTRY_HIDDEN != 0,
        code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        (directory, store)
    }

    fn account(last: u8) -> AccountId {
        AccountId::from_bytes([last; 32])
    }

    fn room(last: u8) -> RoomId {
        RoomId::from_bytes([last; 32])
    }

    /// #173: lock, unlock and list; the two kinds keep their own rows.
    #[test]
    fn locks_round_trip_by_kind_and_account() {
        let (_directory, store) = store();
        let me = account(1);
        let dm = ChatLockTarget::dm(account(2));
        let group = ChatLockTarget::room(room(3));
        store.chat_locks().lock(me, dm, 10).unwrap();
        store.chat_locks().lock(me, group, 20).unwrap();
        store.chat_locks().lock(account(9), dm, 30).unwrap();

        let rows = store.chat_locks().list(me);
        assert_eq!(rows, vec![(dm, 10), (group, 20)]);
        let targets = store.chat_locks().try_targets(me).unwrap();
        assert!(targets.contains(&dm));
        assert!(targets.contains(&group));
        assert!(
            !store
                .chat_locks()
                .try_targets(account(8))
                .unwrap()
                .contains(&dm)
        );

        store.chat_locks().unlock(me, dm).unwrap();
        assert_eq!(store.chat_locks().list(me), vec![(group, 20)]);
        // Another account's row for the same target stays.
        assert!(
            store
                .chat_locks()
                .try_targets(account(9))
                .unwrap()
                .contains(&dm)
        );
    }

    /// #173: a read drops the rows of chats that no longer exist.
    #[test]
    fn retain_drops_rows_whose_chat_is_gone() {
        let (_directory, store) = store();
        let me = account(1);
        let kept = ChatLockTarget::dm(account(2));
        let gone = ChatLockTarget::room(room(3));
        store.chat_locks().lock(me, kept, 10).unwrap();
        store.chat_locks().lock(me, gone, 20).unwrap();
        assert_eq!(
            store
                .chat_locks()
                .retain(me, &BTreeSet::from([kept]))
                .unwrap(),
            1
        );
        assert_eq!(store.chat_locks().list(me), vec![(kept, 10)]);
    }

    /// #173: settings round trip, including a code's salt and hash.
    #[test]
    fn settings_round_trip() {
        let (_directory, store) = store();
        let me = account(1);
        assert_eq!(store.chat_locks().settings(me), ChatLockSettings::default());

        let settings = ChatLockSettings {
            entry_hidden: true,
            code: Some(ChatLockCode {
                salt: [7; 16],
                hash: [9; 32],
            }),
        };
        store.chat_locks().set_settings(me, settings).unwrap();
        assert_eq!(store.chat_locks().settings(me), settings);
    }

    /// #173: an unreadable table reads as nothing locked and the default settings.
    #[test]
    fn unreadable_tables_read_as_empty() {
        let (_directory, store) = store();
        let me = account(1);
        store
            .chat_locks()
            .lock(me, ChatLockTarget::dm(account(2)), 10)
            .unwrap();
        store
            .chat_locks()
            .set_settings(
                me,
                ChatLockSettings {
                    entry_hidden: true,
                    code: None,
                },
            )
            .unwrap();

        let write = store.database().begin_write().unwrap();
        write.delete_table(schema::CHAT_LOCKS).unwrap();
        write.delete_table(schema::CHAT_LOCK_SETTINGS).unwrap();
        write.commit().unwrap();

        assert!(store.chat_locks().list(me).is_empty());
        assert!(
            store.chat_locks().try_targets(me).is_err(),
            "a caller that must not unlock on a failed read sees the error"
        );
        assert_eq!(store.chat_locks().settings(me), ChatLockSettings::default());
    }

    /// FC-12: a settings row from a newer app is good data, never the defaults. The guard path
    /// asks `try_settings` and keeps chats locked rather than dropping a future policy.
    #[test]
    fn a_future_settings_row_does_not_unlock() {
        let (_directory, store) = store();
        let me = account(1);
        let mut encoded = encode_settings(ChatLockSettings {
            entry_hidden: true,
            code: Some(ChatLockCode {
                salt: [1; 16],
                hash: [2; 32],
            }),
        });
        encoded[0..2].copy_from_slice(&(SETTINGS_VERSION + 1).to_be_bytes());
        let checksum =
            blake3::derive_key(SETTINGS_CHECKSUM_CONTEXT, &encoded[..SETTINGS_BODY_BYTES]);
        encoded[SETTINGS_BODY_BYTES..].copy_from_slice(&checksum);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::CHAT_LOCK_SETTINGS)
            .unwrap()
            .insert(me.as_bytes().as_slice(), encoded.as_slice())
            .unwrap();
        write.commit().unwrap();

        assert!(matches!(
            store.chat_locks().try_settings(me),
            Err(StoreError::NeedsNewerApp(_))
        ));
    }

    /// FC-12: a longer row from a newer app is good data, not defaults, and this build never
    /// overwrites it with its own layout.
    #[test]
    fn a_longer_future_settings_row_is_not_defaults_and_is_not_overwritten() {
        let (_directory, store) = store();
        let me = account(1);
        let mut row = vec![0_u8; SETTINGS_RECORD_BYTES + 8];
        row[..2].copy_from_slice(&(SETTINGS_VERSION + 1).to_be_bytes());
        row[2] = SETTINGS_FLAG_ENTRY_HIDDEN;
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::CHAT_LOCK_SETTINGS)
            .unwrap()
            .insert(me.as_bytes().as_slice(), row.as_slice())
            .unwrap();
        write.commit().unwrap();

        assert!(matches!(
            store.chat_locks().try_settings(me),
            Err(StoreError::NeedsNewerApp(_))
        ));
        assert!(matches!(
            store.chat_locks().set_settings(
                me,
                ChatLockSettings {
                    entry_hidden: false,
                    code: None,
                }
            ),
            Err(StoreError::NeedsNewerApp(_))
        ));
        let read = store.database().begin_read().unwrap();
        let stored = read
            .open_table(schema::CHAT_LOCK_SETTINGS)
            .unwrap()
            .get(me.as_bytes().as_slice())
            .unwrap()
            .unwrap();
        assert_eq!(stored.value(), row.as_slice());
    }

    /// #173: a settings row with a broken checksum reads as the defaults.
    #[test]
    fn a_corrupt_settings_row_reads_as_default() {
        let (_directory, store) = store();
        let me = account(1);
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::CHAT_LOCK_SETTINGS).unwrap();
            table
                .insert(
                    me.as_bytes().as_slice(),
                    [0_u8; SETTINGS_RECORD_BYTES].as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
        assert_eq!(store.chat_locks().settings(me), ChatLockSettings::default());
    }

    /// The code-attempt throttle is durable and belongs to the account.
    #[test]
    fn attempts_round_trip_and_survive_a_reopen() {
        let (directory, store) = store();
        let me = account(1);
        let other = account(2);
        let attempts = ChatLockAttempts {
            wrong: 7,
            last_wrong_ms: 10,
            blocked_until_ms: 70,
        };
        store.chat_locks().set_attempts(me, attempts).unwrap();
        assert_eq!(store.chat_locks().attempts(me).unwrap(), attempts);
        assert_eq!(
            store.chat_locks().attempts(other).unwrap(),
            ChatLockAttempts::default()
        );
        drop(store);
        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(reopened.chat_locks().attempts(me).unwrap(), attempts);
        reopened
            .chat_locks()
            .set_attempts(me, ChatLockAttempts::default())
            .unwrap();
        assert_eq!(
            reopened.chat_locks().attempts(me).unwrap(),
            ChatLockAttempts::default()
        );
    }
}
