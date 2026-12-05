//! Last-seen evidence for the scoped protocol's online presence (ADR 0055
//! plan slice S44c, owner decisions 79 and 80): per (room, account), a
//! reduced record of the account's newest valid presence state -- its
//! identity and ordering fields, the flags, and the last-seen time this
//! device derived from it (the state's creation time clamped to receipt).
//! The full signed state and its extension (including any activity label)
//! are deliberately not stored -- except a tombstone's: a HIDDEN record is
//! the account's tombstone, which shows no last seen, lets no evidence older
//! than it be taken again, and keeps its signed state as the proof a cold
//! peer is served after a restart, so a hide keeps spreading. A HIDDEN state
//! carries no activity (its shape refuses one), so that proof holds none.
//!
//! `hub-app`'s presence book is the only writer: it puts an account's row
//! when the account turns offline (expiry or an OFFLINE state) and at once
//! for a tombstone, deletes it on the member's removal and a Space's rows as
//! this device leaves it, and reads a Space's rows when the Space's book
//! starts. What it may still serve to a cold peer while the Space's book
//! runs is held in memory by the book, never read back from this table. What
//! this table enforces on its own: a row names its room and account and was
//! created no earlier than its last-seen time; and a row yields only to
//! later evidence ([`RoomScopedLastSeen::yields_to`]): an account's last seen
//! never goes back, and a tombstone yields to a state of the device that hid
//! only when that state supersedes it, however far that device's clock runs
//! ahead. A row is local to this device.
//!
//! A put is committed without waiting for the disk (redb's
//! `Durability::None`), riding the next immediately durable commit to this
//! store: a crash that loses one only shows the account's older last seen
//! until its devices are seen again. The book has the disk catch up with its
//! tombstones soon after they come ([`Store::sync_room_scoped_last_seen`]),
//! and a delete waits for the disk, because they keep what a member asked to
//! hide.
//!
//! P-NO-CAPS D4: the rows are a cache, never refused. Once they reach
//! [`ROOM_SCOPED_LAST_SEEN_CACHE_ROWS`], a new row evicts the
//! [`EVICTION_BATCH`] oldest by last seen first, tombstones only once no
//! other row is left to evict -- one scan per batch, so about one row read
//! per row stored. A row that does not decode is skipped by every read,
//! evicted first and replaced by the next evidence of its account.

use hub_core::{
    ids::{AccountId, DeviceId, RoomId},
    limits::{LAST_SEEN_RETENTION_MS, PRESENCE_SNAPSHOT_PAGE_STATES},
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
/// The store schema carries the row layout; no older reader exists
/// (pre-release stores start fresh). A tombstone's row appends its signed
/// state after the fixed fields.
const VALUE_VERSION: u16 = 1;
/// Version, last seen, created time, sequence, generation and flags.
const VALUE_FIXED_BYTES: usize = size_of::<u16>() + 8 + 8 + 8 + 4 + 1;
/// The reduced identity: room, account and device ids plus incarnation.
const VALUE_ID_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 16;
const VALUE_BYTES: usize = VALUE_FIXED_BYTES + VALUE_ID_BYTES;

/// The last-seen rows this store keeps before it evicts the oldest (see the
/// module doc): the members of every Space it holds rows of, together.
pub const ROOM_SCOPED_LAST_SEEN_CACHE_ROWS: usize = 65_536;

/// How many of the oldest rows one eviction drops.
const EVICTION_BATCH: usize = ROOM_SCOPED_LAST_SEEN_CACHE_ROWS / 16;

/// Bound on the rows one put writes: a presence book puts at most one
/// snapshot page's worth of accounts in one sweep.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT: usize = PRESENCE_SNAPSHOT_PAGE_STATES;

/// One account's last-seen evidence in one Space: the identity and ordering
/// fields of the presence state it rests on, its flags, and the last-seen
/// time derived from it. The state's extension (including any activity) and
/// signature are never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedLastSeen {
    /// The state's creation time, clamped to the time this device received
    /// it.
    pub last_seen_ms: u64,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub incarnation: PresenceIncarnation,
    pub sequence: u64,
    pub created_at_ms: u64,
    pub flags: PresenceFlags,
    /// A tombstone's signed `HIDDEN` state, which a cold peer is served (see
    /// the module doc); `None` for every other row.
    pub proof: Option<SignedPresenceState>,
}

impl RoomScopedLastSeen {
    /// The reduced record of `state`, seen at `last_seen_ms`.
    #[must_use]
    pub fn of_state(last_seen_ms: u64, state: &SignedPresenceState) -> Self {
        let unsigned = &state.unsigned;
        Self {
            last_seen_ms,
            room_id: unsigned.room_id,
            account_id: unsigned.account_id,
            device_id: unsigned.device_id,
            device_generation: unsigned.device_generation,
            incarnation: unsigned.incarnation,
            sequence: unsigned.sequence,
            created_at_ms: unsigned.created_at_ms,
            flags: unsigned.flags,
            proof: unsigned
                .flags
                .contains(PresenceFlags::HIDDEN)
                .then(|| state.clone()),
        }
    }

    /// The reduced record as an unsigned state with an empty extension, for
    /// the ordering rules only: it is never signed or sent.
    #[must_use]
    pub fn unsigned(&self) -> PresenceStateUnsigned {
        PresenceStateUnsigned {
            version: hub_core::wire::WireVersion::new(),
            room_id: self.room_id,
            account_id: self.account_id,
            device_id: self.device_id,
            device_generation: self.device_generation,
            incarnation: self.incarnation,
            sequence: self.sequence,
            flags: self.flags,
            created_at_ms: self.created_at_ms,
            ext: PresenceStateExt::default(),
        }
    }

    /// Whether this row is the account's tombstone: a `HIDDEN` state.
    #[must_use]
    pub fn is_tombstone(&self) -> bool {
        self.flags.contains(PresenceFlags::HIDDEN)
    }

    /// Whether this row's state went offline.
    #[must_use]
    pub fn is_offline(&self) -> bool {
        self.flags.contains(PresenceFlags::OFFLINE)
    }

    /// Whether this row, an account's, yields to evidence of `incoming`, a
    /// state of the same account, seen at `last_seen_ms` (see the module
    /// doc). A tombstone yields to a state of the device that hid only when
    /// that state supersedes it, whatever the clocks say; a tombstone of the
    /// device this row's state came from replaces the row when it supersedes
    /// that state; everything else yields only to a later last seen.
    #[must_use]
    pub fn yields_to(&self, incoming: &PresenceStateUnsigned, last_seen_ms: u64) -> bool {
        let held = self.unsigned();
        let same_device = held.device_id == incoming.device_id;
        if same_device && held.flags.contains(PresenceFlags::HIDDEN) {
            return incoming.supersedes(&held);
        }
        let hides = same_device && incoming.flags.contains(PresenceFlags::HIDDEN);
        self.last_seen_ms < last_seen_ms || (hides && incoming.supersedes(&held))
    }
}

impl Store {
    /// Puts each entry of `entries` as its state's (room, account) row, in
    /// one write transaction committed without waiting for the disk (see the
    /// module doc), unless the row held does not yield to it
    /// ([`RoomScopedLastSeen::yields_to`]): an account's last seen never goes
    /// back, and repeating a put is idempotent. Refuses the whole put,
    /// writing nothing, when an entry is malformed or when its last seen is
    /// zero or later than its state's creation time. A new row into a full
    /// cache evicts the oldest rows first (see the module doc).
    pub fn put_room_scoped_last_seen(
        &self,
        entries: &[RoomScopedLastSeen],
    ) -> Result<(), RoomScopedLastSeenError> {
        if entries.is_empty() {
            return Ok(());
        }
        if entries.len() > MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT {
            return Err(RoomScopedLastSeenError::TooManyEntries);
        }
        let mut encoded = Vec::with_capacity(entries.len());
        for entry in entries {
            validate_entry(entry)?;
            encoded.push((
                encode_key(entry.room_id, entry.account_id),
                entry,
                encode_value(entry)?,
            ));
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::None)?;
        let mut changed = false;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
            let mut count = table.len()?;
            for (key, entry, value) in encoded {
                // A row that does not decode is replaced like a missing one.
                let held = table
                    .get(key.as_slice())?
                    .map(|row| decode_row(key.as_slice(), row.value()).ok());
                match held {
                    Some(Some(held)) if !held.yields_to(&entry.unsigned(), entry.last_seen_ms) => {
                        continue;
                    }
                    Some(_) => {}
                    None => {
                        if count >= ROOM_SCOPED_LAST_SEEN_CACHE_ROWS as u64 {
                            evict_oldest(&mut table)?;
                            count = table.len()?;
                        }
                        count += 1;
                    }
                }
                table.insert(key.as_slice(), value.as_slice())?;
                changed = true;
                self.note_last_seen_expiry(entry.last_seen_ms);
            }
        }
        if changed {
            write.commit()?;
        } else {
            write.abort()?;
        }
        Ok(())
    }

    /// Every account's last-seen evidence in `room_id`, in ascending account
    /// order: one prefix scan. A row that does not decode is left out.
    pub fn room_scoped_last_seen(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedLastSeen>, RoomScopedLastSeenError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
        let start = encode_key(room_id, AccountId::from_bytes([0; 32]));
        let end = encode_key(room_id, AccountId::from_bytes([u8::MAX; 32]));
        let mut rows = Vec::new();
        for row in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
            rows.extend(decode_row(key.value(), value.value()).ok());
        }
        Ok(rows)
    }

    /// Deletes `account_id`'s last-seen evidence or tombstone in `room_id`,
    /// waiting for the disk, as the member's removal asks; returns whether
    /// there was any.
    pub fn delete_room_scoped_last_seen(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<bool, RoomScopedLastSeenError> {
        let key = encode_key(room_id, account_id);
        let write = self.begin_durable_write()?;
        let existed = write
            .open_table(schema::ROOM_SCOPED_LAST_SEEN)?
            .remove(key.as_slice())?
            .is_some();
        if existed {
            self.commit_durable(write)?;
        } else {
            write.abort()?;
        }
        Ok(existed)
    }

    /// Deletes every account's last-seen evidence and tombstone in
    /// `room_id`, waiting for the disk, as this device leaving the Space
    /// asks; returns how many rows went.
    pub fn clear_room_scoped_last_seen(
        &self,
        room_id: RoomId,
    ) -> Result<usize, RoomScopedLastSeenError> {
        let start = encode_key(room_id, AccountId::from_bytes([0; 32]));
        let end = encode_key(room_id, AccountId::from_bytes([u8::MAX; 32]));
        let write = self.begin_durable_write()?;
        let cleared = {
            let mut table = write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
            let mut keys = Vec::new();
            for row in table.range(start.as_slice()..=end.as_slice())? {
                let (key, _) = row?;
                keys.push(key.value().to_vec());
            }
            for key in &keys {
                table.remove(key.as_slice())?;
            }
            keys.len()
        };
        if cleared == 0 {
            write.abort()?;
        } else {
            self.commit_durable(write)?;
        }
        Ok(cleared)
    }

    /// Waits for the disk to hold every put before this call (see the module
    /// doc): one immediately durable commit, which carries the earlier ones.
    pub fn sync_room_scoped_last_seen(&self) -> Result<(), RoomScopedLastSeenError> {
        let write = self.begin_durable_write()?;
        write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
        self.commit_durable(write)?;
        Ok(())
    }

    /// Deletes every row whose last seen lies more than
    /// [`LAST_SEEN_RETENTION_MS`] before `now_ms`, in one write transaction
    /// committed without waiting for the disk (a lost prune runs again), and
    /// returns how many it deleted. Before the earliest row this process knows of can expire,
    /// it returns at once without reading the table: the Space book loads call it often.
    pub fn prune_room_scoped_last_seen(
        &self,
        now_ms: u64,
    ) -> Result<usize, RoomScopedLastSeenError> {
        if now_ms
            < self
                .room_scoped_last_seen_expiry
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(0);
        }
        let mut next_expiry = u64::MAX;
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::None)?;
        let pruned = {
            let mut table = write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
            let mut expired = Vec::new();
            for row in table.iter()? {
                let (key, value) = row?;
                // A row that does not decode goes too.
                let kept = decode_row(key.value(), value.value()).ok().filter(|row| {
                    now_ms.saturating_sub(row.last_seen_ms) <= LAST_SEEN_RETENTION_MS
                });
                match kept {
                    Some(row) => next_expiry = next_expiry.min(expiry_of(row.last_seen_ms)),
                    None => expired.push(key.value().to_vec()),
                }
            }
            for key in &expired {
                table.remove(key.as_slice())?;
            }
            expired.len()
        };
        // Set while this write still holds the writer: a put (which lowers the mark) runs before
        // the scan or after this store, never between.
        self.room_scoped_last_seen_expiry
            .store(next_expiry, std::sync::atomic::Ordering::Release);
        if pruned == 0 {
            write.abort()?;
        } else if let Err(error) = write.commit() {
            // Nothing was deleted: the next call scans again.
            self.room_scoped_last_seen_expiry
                .store(0, std::sync::atomic::Ordering::Release);
            return Err(StoreError::from(error).into());
        }
        Ok(pruned)
    }

    fn note_last_seen_expiry(&self, last_seen_ms: u64) {
        self.room_scoped_last_seen_expiry
            .fetch_min(expiry_of(last_seen_ms), std::sync::atomic::Ordering::AcqRel);
    }
}

/// The first time a row last seen at `last_seen_ms` is pruned.
fn expiry_of(last_seen_ms: u64) -> u64 {
    last_seen_ms
        .saturating_add(LAST_SEEN_RETENTION_MS)
        .saturating_add(1)
}

fn validate_entry(entry: &RoomScopedLastSeen) -> Result<(), RoomScopedLastSeenError> {
    if entry.unsigned().validate_shape().is_err()
        || entry.last_seen_ms == 0
        || entry.last_seen_ms > entry.created_at_ms
    {
        return Err(RoomScopedLastSeenError::InvalidEntry);
    }
    // Only a tombstone keeps a signed state, and only its own: the reduced
    // fields are that state's, and it carries no activity.
    if let Some(proof) = &entry.proof {
        let mut reduced = entry.unsigned();
        reduced.ext = proof.unsigned.ext.clone();
        if !entry.is_tombstone()
            || proof.unsigned != reduced
            || proof.unsigned.ext.activity.is_some()
            || proof.validate_shape().is_err()
        {
            return Err(RoomScopedLastSeenError::InvalidEntry);
        }
    }
    Ok(())
}

/// Drops the [`EVICTION_BATCH`] oldest rows (see the module doc): rows that
/// do not decode first, then evidence by last seen, then tombstones.
fn evict_oldest(table: &mut redb::Table<&[u8], &[u8]>) -> Result<(), RoomScopedLastSeenError> {
    let mut ages: Vec<(bool, u64, Vec<u8>)> = Vec::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let (tombstone, last_seen_ms) = decode_row(key.value(), value.value())
            .map_or((false, 0), |row| (row.is_tombstone(), row.last_seen_ms));
        ages.push((tombstone, last_seen_ms, key.value().to_vec()));
    }
    ages.sort_unstable();
    for (_, _, key) in ages.into_iter().take(EVICTION_BATCH) {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

fn encode_key(room_id: RoomId, account_id: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    key[RoomId::BYTE_LEN..].copy_from_slice(account_id.as_bytes());
    key
}

fn encode_value(entry: &RoomScopedLastSeen) -> Result<Vec<u8>, RoomScopedLastSeenError> {
    validate_entry(entry)?;
    let mut value = Vec::with_capacity(VALUE_BYTES);
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&entry.last_seen_ms.to_be_bytes());
    value.extend_from_slice(&entry.created_at_ms.to_be_bytes());
    value.extend_from_slice(&entry.sequence.to_be_bytes());
    value.extend_from_slice(&entry.device_generation.to_be_bytes());
    value.push(entry.flags.bits());
    value.extend_from_slice(entry.room_id.as_bytes());
    value.extend_from_slice(entry.account_id.as_bytes());
    value.extend_from_slice(entry.device_id.as_bytes());
    value.extend_from_slice(entry.incarnation.as_bytes());
    debug_assert_eq!(value.len(), VALUE_BYTES);
    if let Some(proof) = &entry.proof {
        value.extend_from_slice(
            &hub_core::codec::encode_canonical_body(proof)
                .map_err(|_| RoomScopedLastSeenError::InvalidEntry)?,
        );
    }
    Ok(value)
}

/// Decodes one row, checking everything a put checked and that the record
/// names the row's own room and account.
fn decode_row(key: &[u8], value: &[u8]) -> Result<RoomScopedLastSeen, RoomScopedLastSeenError> {
    if key.len() != KEY_BYTES || value.len() < VALUE_BYTES {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    let version = u16::from_be_bytes([value[0], value[1]]);
    if version != VALUE_VERSION {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    let read_u64 = |at: usize| {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&value[at..at + 8]);
        u64::from_be_bytes(bytes)
    };
    let read_u32 = |at: usize| {
        let mut bytes = [0_u8; 4];
        bytes.copy_from_slice(&value[at..at + 4]);
        u32::from_be_bytes(bytes)
    };
    let mut room_id = [0_u8; RoomId::BYTE_LEN];
    let mut account_id = [0_u8; AccountId::BYTE_LEN];
    let mut device_id = [0_u8; DeviceId::BYTE_LEN];
    let mut incarnation = [0_u8; 16];
    let ids = VALUE_FIXED_BYTES;
    room_id.copy_from_slice(&value[ids..ids + RoomId::BYTE_LEN]);
    let account = ids + RoomId::BYTE_LEN;
    account_id.copy_from_slice(&value[account..account + AccountId::BYTE_LEN]);
    let device = account + AccountId::BYTE_LEN;
    device_id.copy_from_slice(&value[device..device + DeviceId::BYTE_LEN]);
    let inc = device + DeviceId::BYTE_LEN;
    incarnation.copy_from_slice(&value[inc..inc + 16]);
    let entry = RoomScopedLastSeen {
        last_seen_ms: read_u64(2),
        created_at_ms: read_u64(10),
        sequence: read_u64(18),
        device_generation: read_u32(26),
        flags: PresenceFlags::from_bits(value[30]).map_err(|_| RoomScopedLastSeenError::Corrupt)?,
        room_id: RoomId::from_bytes(room_id),
        account_id: AccountId::from_bytes(account_id),
        device_id: DeviceId::from_bytes(device_id),
        incarnation: PresenceIncarnation::from_bytes(incarnation),
        proof: match &value[VALUE_BYTES..] {
            [] => None,
            proof => Some(
                hub_core::codec::decode_canonical_body::<SignedPresenceState>(proof)
                    .map_err(|_| RoomScopedLastSeenError::Corrupt)?,
            ),
        },
    };
    validate_entry(&entry).map_err(|_| RoomScopedLastSeenError::Corrupt)?;
    if encode_key(entry.room_id, entry.account_id).as_slice() != key {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    Ok(entry)
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedLastSeenError {
    #[error("room-scoped last-seen entry is malformed or later than its state")]
    InvalidEntry,
    #[error("room-scoped last-seen put names too many entries")]
    TooManyEntries,
    #[error("room-scoped last-seen table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

store_error_from_redb!(RoomScopedLastSeenError);

#[cfg(test)]
mod tests {
    use hub_core::{ids::DeviceId, presence_state::SignedPresenceState};

    use super::*;

    const CREATED_AT_MS: u64 = 1_790_000_000_000;

    fn entry(room: u8, account: u8, created_at_ms: u64) -> RoomScopedLastSeen {
        RoomScopedLastSeen {
            last_seen_ms: created_at_ms,
            room_id: RoomId::from_bytes([room; 32]),
            account_id: AccountId::from_bytes([account; 32]),
            device_id: DeviceId::from_bytes([5; 32]),
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([6; 16]),
            sequence: 1,
            created_at_ms,
            flags: PresenceFlags::OFFLINE,
            proof: None,
        }
    }

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }

    #[test]
    fn stored_rows_are_reduced_and_never_carry_an_activity_label() {
        use hub_core::{
            bounded::BoundedString,
            presence_state::{PresenceActivity, PresenceStateExt},
            wire::{Ed25519Signature, WireVersion},
        };

        let mut state = SignedPresenceState {
            version: WireVersion::new(),
            unsigned: PresenceStateUnsigned {
                version: WireVersion::new(),
                room_id: room(1),
                account_id: AccountId::from_bytes([3; 32]),
                device_id: DeviceId::from_bytes([5; 32]),
                device_generation: 1,
                incarnation: PresenceIncarnation::from_bytes([6; 16]),
                sequence: 7,
                flags: PresenceFlags::OFFLINE,
                created_at_ms: CREATED_AT_MS,
                ext: PresenceStateExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        };
        let label = "A private song title";
        state.unsigned.ext.activity = Some(PresenceActivity {
            kind: PresenceActivity::LISTENING,
            label: BoundedString::new(label.to_owned()).unwrap(),
            started_at_ms: None,
        });
        let row = RoomScopedLastSeen::of_state(CREATED_AT_MS, &state);
        let value = encode_value(&row).unwrap();
        assert!(
            !value
                .windows(label.len())
                .any(|window| window == label.as_bytes()),
            "the reduced row carries no activity label"
        );
        assert_eq!(row.sequence, 7);
        assert_eq!(row.flags, PresenceFlags::OFFLINE);
        assert_eq!(
            decode_row(&encode_key(row.room_id, row.account_id), &value).unwrap(),
            row
        );
    }

    fn signed(flags: PresenceFlags, sequence: u64) -> SignedPresenceState {
        use hub_core::{
            presence_state::PresenceStateExt,
            wire::{Ed25519Signature, WireVersion},
        };
        SignedPresenceState {
            version: WireVersion::new(),
            unsigned: PresenceStateUnsigned {
                version: WireVersion::new(),
                room_id: room(1),
                account_id: AccountId::from_bytes([3; 32]),
                device_id: DeviceId::from_bytes([5; 32]),
                device_generation: 1,
                incarnation: PresenceIncarnation::from_bytes([6; 16]),
                sequence,
                flags,
                created_at_ms: CREATED_AT_MS,
                ext: PresenceStateExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        }
    }

    /// A tombstone keeps its signed HIDDEN state across a restart, so the
    /// hide can still be served to a cold peer; other rows keep none, and a
    /// proof that is not the row's own tombstone is refused.
    #[test]
    fn a_tombstone_keeps_its_signed_state_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let hidden = signed(PresenceFlags::OFFLINE | PresenceFlags::HIDDEN, 4);
        let tombstone = RoomScopedLastSeen::of_state(CREATED_AT_MS, &hidden);
        assert_eq!(tombstone.proof.as_ref(), Some(&hidden));
        let offline =
            RoomScopedLastSeen::of_state(CREATED_AT_MS, &signed(PresenceFlags::OFFLINE, 4));
        assert_eq!(offline.proof, None);
        store
            .put_room_scoped_last_seen(std::slice::from_ref(&tombstone))
            .unwrap();
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        let rows = reopened.room_scoped_last_seen(room(1)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].proof.as_ref(), Some(&hidden));

        let mut foreign = tombstone.clone();
        foreign.proof = Some(signed(PresenceFlags::OFFLINE | PresenceFlags::HIDDEN, 5));
        let mut on_evidence = offline;
        on_evidence.proof = Some(hidden);
        for invalid in [foreign, on_evidence] {
            assert!(matches!(
                reopened.put_room_scoped_last_seen(&[invalid]),
                Err(RoomScopedLastSeenError::InvalidEntry)
            ));
        }
    }

    /// P-NO-CAPS D4: a full cache evicts its oldest evidence instead of
    /// refusing a new row, and keeps tombstones while evidence is left.
    #[test]
    fn last_seen_table_evicts_oldest_evidence_before_tombstones() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut tombstone = entry(1, 3, CREATED_AT_MS - 10);
        tombstone.flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let oldest = entry(1, 4, CREATED_AT_MS - 5);
        store
            .put_room_scoped_last_seen(&[tombstone.clone(), oldest])
            .unwrap();
        // Fills the cache with newer evidence, written straight to the table.
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_LAST_SEEN).unwrap();
            for index in 2..ROOM_SCOPED_LAST_SEEN_CACHE_ROWS {
                let mut filler = entry(2, 0, CREATED_AT_MS);
                let mut account = [0_u8; 32];
                account[..8].copy_from_slice(&(index as u64).to_be_bytes());
                account[31] = 1;
                filler.account_id = AccountId::from_bytes(account);
                let key = encode_key(room(2), filler.account_id);
                table
                    .insert(key.as_slice(), encode_value(&filler).unwrap().as_slice())
                    .unwrap();
            }
        }
        write.commit().unwrap();

        let newcomer = entry(1, 5, CREATED_AT_MS + 10);
        store
            .put_room_scoped_last_seen(std::slice::from_ref(&newcomer))
            .unwrap();
        assert_eq!(
            store.room_scoped_last_seen(room(1)).unwrap(),
            vec![tombstone, newcomer],
            "the oldest evidence went; the tombstone and the new row stayed"
        );
    }

    #[test]
    fn last_seen_rows_are_put_in_a_batch_read_per_room_and_survive_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert!(store.room_scoped_last_seen(room(1)).unwrap().is_empty());

        // A future-dated state keeps its signed time; its last seen is the
        // receipt time it was clamped to.
        let clamped = RoomScopedLastSeen {
            last_seen_ms: CREATED_AT_MS - 1_000,
            ..entry(1, 4, CREATED_AT_MS)
        };
        let batch = [
            entry(1, 3, CREATED_AT_MS),
            clamped.clone(),
            entry(2, 3, CREATED_AT_MS),
        ];
        store.put_room_scoped_last_seen(&batch).unwrap();
        assert_eq!(
            store.room_scoped_last_seen(room(1)).unwrap(),
            vec![entry(1, 3, CREATED_AT_MS), clamped.clone()]
        );
        assert_eq!(
            store.room_scoped_last_seen(room(2)).unwrap(),
            vec![entry(2, 3, CREATED_AT_MS)]
        );
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened.room_scoped_last_seen(room(1)).unwrap(),
            vec![entry(1, 3, CREATED_AT_MS), clamped]
        );
    }

    #[test]
    fn last_seen_never_goes_back() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let later = entry(1, 3, CREATED_AT_MS + 60_000);
        store
            .put_room_scoped_last_seen(std::slice::from_ref(&later))
            .unwrap();

        // An older or equal last seen leaves the row; a newer one replaces
        // it, whichever device's state it rests on.
        store
            .put_room_scoped_last_seen(&[entry(1, 3, CREATED_AT_MS), later.clone()])
            .unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![later]);
        let mut newer = entry(1, 3, CREATED_AT_MS + 120_000);
        newer.device_id = DeviceId::from_bytes([7; 32]);
        store.put_room_scoped_last_seen(&[newer.clone()]).unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![newer]);
    }

    #[test]
    fn malformed_or_unclamped_entries_are_refused_whole() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut hidden_online = entry(1, 4, CREATED_AT_MS);
        hidden_online.flags = PresenceFlags::HIDDEN;
        let mut zero_device = entry(1, 4, CREATED_AT_MS);
        zero_device.device_id = DeviceId::from_bytes([0; 32]);
        let after_creation = RoomScopedLastSeen {
            last_seen_ms: CREATED_AT_MS + 1,
            ..entry(1, 4, CREATED_AT_MS)
        };
        let zero_time = RoomScopedLastSeen {
            last_seen_ms: 0,
            ..entry(1, 4, CREATED_AT_MS)
        };
        for invalid in [hidden_online, zero_device, after_creation, zero_time] {
            assert!(matches!(
                store.put_room_scoped_last_seen(&[entry(1, 3, CREATED_AT_MS), invalid]),
                Err(RoomScopedLastSeenError::InvalidEntry)
            ));
        }
        assert!(store.room_scoped_last_seen(room(1)).unwrap().is_empty());

        let one = entry(1, 3, CREATED_AT_MS);
        let too_many = vec![one; MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT + 1];
        assert!(matches!(
            store.put_room_scoped_last_seen(&too_many),
            Err(RoomScopedLastSeenError::TooManyEntries)
        ));
        store.put_room_scoped_last_seen(&[]).unwrap();
    }

    /// A HIDDEN state is kept as the account's tombstone: it replaces older
    /// evidence, refuses older evidence after it, survives a restart, and
    /// only newer evidence replaces it.
    #[test]
    fn a_tombstone_replaces_older_evidence_and_refuses_it_after() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let evidence = entry(1, 3, CREATED_AT_MS);
        let mut tombstone = entry(1, 3, CREATED_AT_MS + 1_000);
        tombstone.flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        tombstone.sequence = 2;
        store
            .put_room_scoped_last_seen(std::slice::from_ref(&evidence))
            .unwrap();
        store
            .put_room_scoped_last_seen(&[tombstone.clone()])
            .unwrap();
        store.put_room_scoped_last_seen(&[evidence]).unwrap();
        store.sync_room_scoped_last_seen().unwrap();
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened.room_scoped_last_seen(room(1)).unwrap(),
            vec![tombstone]
        );
        let mut newer = entry(1, 3, CREATED_AT_MS + 2_000);
        newer.sequence = 3;
        reopened
            .put_room_scoped_last_seen(&[newer.clone()])
            .unwrap();
        assert_eq!(
            reopened.room_scoped_last_seen(room(1)).unwrap(),
            vec![newer]
        );
    }

    /// Review finding R2-1: a tombstone yields to a state of the device that
    /// hid only when that state supersedes it, even when its clamped time is
    /// later -- the device's clock ran ahead -- while the tombstone itself
    /// replaces a state of its device it supersedes whatever the times.
    #[test]
    fn a_tombstone_outlasts_an_earlier_state_of_its_device_from_a_clock_ahead() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        // The device's last heartbeat, created 120 s ahead of this device's
        // clock and 30 s before the device hid.
        let ahead = CREATED_AT_MS + 90_000;
        let heartbeat = RoomScopedLastSeen {
            last_seen_ms: ahead,
            ..entry(1, 3, ahead)
        };
        let mut hidden = RoomScopedLastSeen {
            last_seen_ms: CREATED_AT_MS,
            ..entry(1, 3, CREATED_AT_MS + 120_000)
        };
        hidden.flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        hidden.sequence = 2;
        store
            .put_room_scoped_last_seen(std::slice::from_ref(&heartbeat))
            .unwrap();
        store.put_room_scoped_last_seen(&[hidden.clone()]).unwrap();
        assert_eq!(
            store.room_scoped_last_seen(room(1)).unwrap(),
            vec![hidden.clone()]
        );
        store.put_room_scoped_last_seen(&[heartbeat]).unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![hidden]);

        // Another device's later evidence shows the account again.
        let mut other = entry(1, 3, CREATED_AT_MS + 1_000);
        other.device_id = DeviceId::from_bytes([7; 32]);
        store.put_room_scoped_last_seen(&[other.clone()]).unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![other]);
    }

    /// Review finding R2-7: leaving a Space clears its rows, and only its.
    #[test]
    fn clearing_a_room_deletes_its_rows_only() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let batch = [
            entry(1, 3, CREATED_AT_MS),
            entry(1, 4, CREATED_AT_MS),
            entry(2, 3, CREATED_AT_MS),
        ];
        store.put_room_scoped_last_seen(&batch).unwrap();
        assert_eq!(store.clear_room_scoped_last_seen(room(1)).unwrap(), 2);
        assert!(store.room_scoped_last_seen(room(1)).unwrap().is_empty());
        assert_eq!(
            store.room_scoped_last_seen(room(2)).unwrap(),
            vec![entry(2, 3, CREATED_AT_MS)]
        );
        assert_eq!(store.clear_room_scoped_last_seen(room(1)).unwrap(), 0);
    }

    #[test]
    fn a_removal_deletes_the_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .put_room_scoped_last_seen(&[entry(1, 3, CREATED_AT_MS), entry(1, 4, CREATED_AT_MS)])
            .unwrap();

        let account = AccountId::from_bytes([3; 32]);
        let delete = |id| store.delete_room_scoped_last_seen(id, account).unwrap();
        assert!(delete(room(1)));
        assert!(!delete(room(1)));
        assert!(!delete(room(2)));
        assert_eq!(
            store.room_scoped_last_seen(room(1)).unwrap(),
            vec![entry(1, 4, CREATED_AT_MS)]
        );
    }

    #[test]
    fn rows_past_thirty_days_are_pruned() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let old = entry(1, 3, CREATED_AT_MS);
        let recent = entry(2, 4, CREATED_AT_MS + 1);
        store
            .put_room_scoped_last_seen(&[old, recent.clone()])
            .unwrap();

        // Exactly the retention later, nothing is past it yet.
        let at_retention = CREATED_AT_MS + LAST_SEEN_RETENTION_MS;
        assert_eq!(store.prune_room_scoped_last_seen(at_retention).unwrap(), 0);
        assert_eq!(
            store.prune_room_scoped_last_seen(at_retention + 1).unwrap(),
            1
        );
        assert!(store.room_scoped_last_seen(room(1)).unwrap().is_empty());
        assert_eq!(store.room_scoped_last_seen(room(2)).unwrap(), vec![recent]);
        assert_eq!(LAST_SEEN_RETENTION_MS, 30 * 24 * 60 * 60 * 1_000);
    }

    /// A prune before the earliest known row can expire reads nothing (the Space book loads call
    /// it often); once that time comes it scans again.
    #[test]
    fn a_prune_before_the_earliest_expiry_reads_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .put_room_scoped_last_seen(&[entry(1, 3, CREATED_AT_MS)])
            .unwrap();
        assert_eq!(store.prune_room_scoped_last_seen(CREATED_AT_MS).unwrap(), 0);
        // A row no put announced (it does not decode, so any scan drops it).
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ROOM_SCOPED_LAST_SEEN)
            .unwrap()
            .insert([9_u8; 3].as_slice(), [9_u8; 3].as_slice())
            .unwrap();
        write.commit().unwrap();
        let expiry = CREATED_AT_MS + LAST_SEEN_RETENTION_MS + 1;
        assert_eq!(store.prune_room_scoped_last_seen(expiry - 1).unwrap(), 0);
        assert_eq!(store.prune_room_scoped_last_seen(expiry).unwrap(), 2);
    }
}
