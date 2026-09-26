//! Last-seen evidence for the scoped protocol's online presence (ADR 0055
//! plan slice S44c, owner decision 79): per (room, account), the account's
//! newest valid presence state across its devices that are not hidden, as
//! its author device signed it, with the last-seen time this device derived
//! from it -- the state's creation time clamped to when this device received
//! it.
//!
//! `hub-app`'s presence book is the only writer: it puts an account's row
//! when the account turns offline (expiry or an OFFLINE state), deletes it on
//! a HIDDEN state or the member's removal, reads a Space's rows once when the
//! Space's book starts, and serves them as proof to cold peers. The signed
//! state is kept so it can be served; this table checks only its shape,
//! never its signature or the author's membership, which the book checked
//! before putting it. What this table enforces on its own: a row's state
//! names the row's room and account, is not hidden, and was created no
//! earlier than its last-seen time; and an account's last seen never goes
//! back (see [`Store::put_room_scoped_last_seen`]). A row is local to this
//! device and never travels anywhere except as that evidence.
//!
//! A put is committed without waiting for the disk (redb's
//! `Durability::None`), riding the next immediately durable commit to this
//! store: a crash that loses one only shows the account's older last seen
//! until its devices are seen again. A delete waits for the disk, because
//! it erases what a member asked to hide.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId},
    limits::{LAST_SEEN_RETENTION_MS, PRESENCE_SNAPSHOT_MAX_STATES},
    presence_state::{PresenceFlags, SignedPresenceState},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
const VALUE_VERSION: u16 = 1;
/// Version and last-seen time; the canonical signed state fills the rest of
/// the value.
const VALUE_FIXED_BYTES: usize = size_of::<u16>() + size_of::<u64>();

/// Per-store cap on last-seen rows: one per member account of each Space this
/// device is in, far below this at MVP scale (500 members per Space), kept
/// as a hard ceiling so a runaway caller cannot grow the table without bound.
pub const MAX_ROOM_SCOPED_LAST_SEEN: usize = 65_536;

/// Bound on the rows one put writes: a presence book puts at most one
/// snapshot's worth of accounts in one sweep.
pub const MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT: usize = PRESENCE_SNAPSHOT_MAX_STATES;

/// One account's last-seen evidence in one Space: the signed presence state
/// it rests on, whose room and account name the row, and the last-seen time
/// derived from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedLastSeen {
    /// The state's creation time, clamped to the time this device received
    /// it.
    pub last_seen_ms: u64,
    pub state: SignedPresenceState,
}

impl Store {
    /// Puts each entry of `entries` as its state's (room, account) row, in
    /// one write transaction committed without waiting for the disk (see the
    /// module doc), unless the row already holds the same or a later last
    /// seen: an account's last seen never goes back, and repeating a put is
    /// idempotent. Refuses the whole put, writing nothing, when an entry is
    /// malformed or hidden, when its last seen is zero or later than its
    /// state's creation time, or when the table would exceed
    /// [`MAX_ROOM_SCOPED_LAST_SEEN`].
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
            let unsigned = &entry.state.unsigned;
            encoded.push((
                encode_key(unsigned.room_id, unsigned.account_id),
                entry.last_seen_ms,
                encode_value(entry)?,
            ));
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        let mut changed = false;
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_LAST_SEEN)
                .map_err(StoreError::from)?;
            let mut count = table.len().map_err(StoreError::from)?;
            for (key, last_seen_ms, value) in encoded {
                let held = table
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|row| decode_row(key.as_slice(), row.value()))
                    .transpose()?;
                match held {
                    Some(held) if held.last_seen_ms >= last_seen_ms => continue,
                    Some(_) => {}
                    None => {
                        ensure_capacity(count)?;
                        count += 1;
                    }
                }
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(StoreError::from)?;
                changed = true;
            }
        }
        if changed {
            write.commit().map_err(StoreError::from)?;
        } else {
            write.abort().map_err(StoreError::from)?;
        }
        Ok(())
    }

    /// Every account's last-seen evidence in `room_id`, in ascending account
    /// order: one prefix scan.
    pub fn room_scoped_last_seen(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedLastSeen>, RoomScopedLastSeenError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_LAST_SEEN)
            .map_err(StoreError::from)?;
        let start = encode_key(room_id, AccountId::from_bytes([0; 32]));
        let end = encode_key(room_id, AccountId::from_bytes([u8::MAX; 32]));
        let mut rows = Vec::new();
        for row in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
            rows.push(decode_row(key.value(), value.value())?);
        }
        Ok(rows)
    }

    /// Deletes `account_id`'s last-seen evidence in `room_id`, waiting for
    /// the disk, as a HIDDEN state or the member's removal asks; returns
    /// whether there was any.
    pub fn delete_room_scoped_last_seen(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<bool, RoomScopedLastSeenError> {
        let key = encode_key(room_id, account_id);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let existed = write
            .open_table(schema::ROOM_SCOPED_LAST_SEEN)
            .map_err(StoreError::from)?
            .remove(key.as_slice())
            .map_err(StoreError::from)?
            .is_some();
        if existed {
            write.commit().map_err(StoreError::from)?;
        } else {
            write.abort().map_err(StoreError::from)?;
        }
        Ok(existed)
    }

    /// Deletes every row whose last seen lies more than
    /// [`LAST_SEEN_RETENTION_MS`] before `now_ms`, in one write transaction
    /// committed without waiting for the disk (a lost prune runs again), and
    /// returns how many it deleted.
    pub fn prune_room_scoped_last_seen(
        &self,
        now_ms: u64,
    ) -> Result<usize, RoomScopedLastSeenError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        let pruned = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_LAST_SEEN)
                .map_err(StoreError::from)?;
            let mut expired = Vec::new();
            for row in table.iter().map_err(StoreError::from)? {
                let (key, value) = row.map_err(StoreError::from)?;
                let row = decode_row(key.value(), value.value())?;
                if now_ms.saturating_sub(row.last_seen_ms) > LAST_SEEN_RETENTION_MS {
                    expired.push(key.value().to_vec());
                }
            }
            for key in &expired {
                table.remove(key.as_slice()).map_err(StoreError::from)?;
            }
            expired.len()
        };
        if pruned == 0 {
            write.abort().map_err(StoreError::from)?;
        } else {
            write.commit().map_err(StoreError::from)?;
        }
        Ok(pruned)
    }
}

fn validate_entry(entry: &RoomScopedLastSeen) -> Result<(), RoomScopedLastSeenError> {
    let unsigned = &entry.state.unsigned;
    if entry.state.validate_shape().is_err()
        || unsigned.flags.contains(PresenceFlags::HIDDEN)
        || entry.last_seen_ms == 0
        || entry.last_seen_ms > unsigned.created_at_ms
    {
        return Err(RoomScopedLastSeenError::InvalidEntry);
    }
    Ok(())
}

fn ensure_capacity(count: u64) -> Result<(), RoomScopedLastSeenError> {
    let maximum =
        u64::try_from(MAX_ROOM_SCOPED_LAST_SEEN).expect("room-scoped last-seen bound fits u64");
    if count > maximum {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    if count == maximum {
        return Err(RoomScopedLastSeenError::QuotaExceeded);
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
    let state =
        encode_canonical_body(&entry.state).map_err(|_| RoomScopedLastSeenError::InvalidEntry)?;
    let mut value = Vec::with_capacity(VALUE_FIXED_BYTES + state.len());
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&entry.last_seen_ms.to_be_bytes());
    value.extend_from_slice(&state);
    Ok(value)
}

/// Decodes one row, checking everything a put checked and that the state
/// names the row's own room and account.
fn decode_row(key: &[u8], value: &[u8]) -> Result<RoomScopedLastSeen, RoomScopedLastSeenError> {
    if key.len() != KEY_BYTES || value.len() <= VALUE_FIXED_BYTES {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    let mut version = [0_u8; 2];
    version.copy_from_slice(&value[..2]);
    if u16::from_be_bytes(version) != VALUE_VERSION {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    let mut last_seen_ms = [0_u8; 8];
    last_seen_ms.copy_from_slice(&value[2..VALUE_FIXED_BYTES]);
    let state = decode_canonical_body::<SignedPresenceState>(&value[VALUE_FIXED_BYTES..])
        .map_err(|_| RoomScopedLastSeenError::Corrupt)?;
    let entry = RoomScopedLastSeen {
        last_seen_ms: u64::from_be_bytes(last_seen_ms),
        state,
    };
    validate_entry(&entry).map_err(|_| RoomScopedLastSeenError::Corrupt)?;
    if encode_key(state.unsigned.room_id, state.unsigned.account_id).as_slice() != key {
        return Err(RoomScopedLastSeenError::Corrupt);
    }
    Ok(entry)
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
    if table.len()? > MAX_ROOM_SCOPED_LAST_SEEN as u64 {
        return Err(StoreError::Corrupt(
            "room-scoped last-seen table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        decode_row(key.value(), value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped last-seen row is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedLastSeenError {
    #[error("room-scoped last-seen entry is malformed, hidden or later than its state")]
    InvalidEntry,
    #[error("room-scoped last-seen put names too many entries")]
    TooManyEntries,
    #[error("room-scoped last-seen table is full")]
    QuotaExceeded,
    #[error("room-scoped last-seen table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::DeviceId,
        presence_state::{PresenceIncarnation, PresenceStateUnsigned},
        wire::{Ed25519Signature, WireVersion},
    };

    use super::*;

    const CREATED_AT_MS: u64 = 1_790_000_000_000;

    fn entry(room: u8, account: u8, created_at_ms: u64) -> RoomScopedLastSeen {
        RoomScopedLastSeen {
            last_seen_ms: created_at_ms,
            state: SignedPresenceState {
                version: WireVersion::new(),
                unsigned: PresenceStateUnsigned {
                    version: WireVersion::new(),
                    room_id: RoomId::from_bytes([room; 32]),
                    account_id: AccountId::from_bytes([account; 32]),
                    device_id: DeviceId::from_bytes([5; 32]),
                    device_generation: 1,
                    incarnation: PresenceIncarnation::from_bytes([6; 16]),
                    sequence: 1,
                    flags: PresenceFlags::OFFLINE,
                    created_at_ms,
                },
                device_signature: Ed25519Signature::from_bytes([9; 64]),
            },
        }
    }

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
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
            clamped,
            entry(2, 3, CREATED_AT_MS),
        ];
        store.put_room_scoped_last_seen(&batch).unwrap();
        assert_eq!(
            store.room_scoped_last_seen(room(1)).unwrap(),
            vec![entry(1, 3, CREATED_AT_MS), clamped]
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
        store.put_room_scoped_last_seen(&[later]).unwrap();

        // An older or equal last seen leaves the row; a newer one replaces
        // it, whichever device's state it rests on.
        store
            .put_room_scoped_last_seen(&[entry(1, 3, CREATED_AT_MS), later])
            .unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![later]);
        let mut newer = entry(1, 3, CREATED_AT_MS + 120_000);
        newer.state.unsigned.device_id = DeviceId::from_bytes([7; 32]);
        store.put_room_scoped_last_seen(&[newer]).unwrap();
        assert_eq!(store.room_scoped_last_seen(room(1)).unwrap(), vec![newer]);
    }

    #[test]
    fn malformed_hidden_or_unclamped_entries_are_refused_whole() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut hidden = entry(1, 4, CREATED_AT_MS);
        hidden.state.unsigned.flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let mut zero_signature = entry(1, 4, CREATED_AT_MS);
        zero_signature.state.device_signature = Ed25519Signature::from_bytes([0; 64]);
        let after_creation = RoomScopedLastSeen {
            last_seen_ms: CREATED_AT_MS + 1,
            ..entry(1, 4, CREATED_AT_MS)
        };
        let zero_time = RoomScopedLastSeen {
            last_seen_ms: 0,
            ..entry(1, 4, CREATED_AT_MS)
        };
        for invalid in [hidden, zero_signature, after_creation, zero_time] {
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

    #[test]
    fn a_hidden_state_or_a_removal_deletes_the_row() {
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
        store.put_room_scoped_last_seen(&[old, recent]).unwrap();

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
}
