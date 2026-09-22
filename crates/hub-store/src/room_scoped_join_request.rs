//! Device-local pending join-request book for the scoped protocol (ADR 0055
//! plan slice S25b1, owner decision 23): while a Space's join policy is
//! `APPROVAL`, the device a non-member's join dials stores that request
//! here, bound per room, until a member holding the invite permission
//! approves or denies it. Nothing here is a signed operation -- the owner
//! decision explicitly rejects a request carrier in the Space scope, since a
//! non-member authors nothing there -- so this table is exactly this
//! device's own local bookkeeping, the same "never travels, never synced"
//! posture [`crate::room_scoped_read_marker`] already documents for its own
//! table, and for the same reason: nothing here has a cross-device identity
//! to reconcile.
//!
//! Keyed by `(room_id, requester_account_id)`, so a requester has at most one
//! pending request per room: a repeat request refreshes the same row's time
//! and self-asserted name rather than accumulating duplicates. `hub-app`'s
//! `scoped_room::join_request` module is the use-case layer on top of this
//! table: it resolves the Space's current join policy and membership before
//! ever calling [`Store::put_room_scoped_join_request`], so this table itself
//! only ever enforces what it *can* verify on its own -- display-name shape
//! and the two bounded quotas below.

use hub_core::ids::{AccountId, RoomId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
const VALUE_VERSION: u16 = 1;
/// version(2) + requested_at_ms(8) + display_name length prefix(1).
const VALUE_HEADER_BYTES: usize = 2 + 8 + 1;
const MAX_DISPLAY_NAME_BYTES: usize = 64;

/// Per-room cap on pending join requests (ADR 0055 plan slice S25b1): a
/// generous ceiling far above any real Space's realistic approval backlog,
/// kept as a hard bound so a runaway or abusive dialer cannot grow one
/// room's book without limit.
pub const MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM: usize = 256;

/// Per-store cap across every room (ADR 0055 plan slice S25b1), matching the
/// defensive-quota convention [`crate::room_scoped_read_marker::MAX_ROOM_SCOPED_READ_MARKERS`]
/// already follows for this device's other per-room scoped tables.
pub const MAX_ROOM_SCOPED_JOIN_REQUESTS: usize = 4_096;

/// One pending join request (ADR 0055 plan slice S25b1). `room_id` is the
/// caller's own query key, not repeated here, mirroring
/// [`crate::room_scoped_read_marker::RoomScopedReadMarkerPosition`]'s own
/// shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedJoinRequest {
    pub requester_account_id: AccountId,
    pub requested_at_ms: u64,
    pub display_name: Option<String>,
}

/// Outcome of [`Store::put_room_scoped_join_request`]: whether this call
/// created the room/requester pair's first row or refreshed its existing one
/// in place. Either way there is exactly one row per `(room_id,
/// requester_account_id)` afterwards -- never a duplicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedJoinRequestPut {
    Inserted,
    Refreshed,
}

impl Store {
    /// Inserts a fresh pending request, or refreshes the existing row for
    /// the same `(room_id, requester_account_id)` with this call's own
    /// `requested_at_ms`/`display_name` -- never a second row for the same
    /// key. `display_name` is trimmed and validated (UTF-8, 1..=64 bytes
    /// after trimming, no control characters) before anything is written;
    /// an invalid name fails the whole call without touching any existing
    /// row. The two quotas below are enforced only when this call would add
    /// a genuinely new row: a refresh of an already-stored request never
    /// fails on either bound.
    pub fn put_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        display_name: Option<&str>,
        requested_at_ms: u64,
    ) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
        let display_name = validate_display_name(display_name)?;
        let key = encode_key(room_id, requester_account_id);
        let value = encode_value(requested_at_ms, display_name.as_deref());

        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let outcome = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
                .map_err(StoreError::from)?;
            let existing = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some();
            if !existing {
                let total = table.len().map_err(StoreError::from)?;
                if total >= MAX_ROOM_SCOPED_JOIN_REQUESTS as u64 {
                    return Err(RoomScopedJoinRequestError::QuotaExceeded);
                }
                let (start, end) = room_prefix_range(room_id);
                let mut per_room: u64 = 0;
                for entry in table
                    .range(start.as_slice()..=end.as_slice())
                    .map_err(StoreError::from)?
                {
                    entry.map_err(StoreError::from)?;
                    per_room += 1;
                }
                if per_room >= MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM as u64 {
                    return Err(RoomScopedJoinRequestError::RoomQuotaExceeded { room_id });
                }
            }
            table
                .insert(key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?;
            if existing {
                RoomScopedJoinRequestPut::Refreshed
            } else {
                RoomScopedJoinRequestPut::Inserted
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    /// Every pending request in `room_id`, oldest first, then by requester
    /// account id -- a deterministic order for a caller (the owner's
    /// approval queue) that has no other natural ordering to fall back on.
    pub fn room_scoped_join_requests(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedJoinRequest>, RoomScopedJoinRequestError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
            .map_err(StoreError::from)?;
        let (start, end) = room_prefix_range(room_id);
        let mut requests = Vec::new();
        for entry in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let requester_account_id = account_id_from_key(key.value())?;
            requests.push(decode_value(requester_account_id, value.value())?);
        }
        requests.sort_by(|a, b| {
            a.requested_at_ms
                .cmp(&b.requested_at_ms)
                .then_with(|| a.requester_account_id.cmp(&b.requester_account_id))
        });
        Ok(requests)
    }

    /// `room_id`'s pending request from `requester_account_id`, or `None` if
    /// it holds none (never requested, already resolved, or refused before
    /// ever being stored).
    pub fn room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<Option<RoomScopedJoinRequest>, RoomScopedJoinRequestError> {
        let key = encode_key(room_id, requester_account_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
            .map_err(StoreError::from)?;
        table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(requester_account_id, value.value()))
            .transpose()
    }

    /// Removes `room_id`'s pending request from `requester_account_id`.
    /// Returns `false` (never an error) when there was none to remove --
    /// approving or denying an already-resolved request is idempotent from
    /// this table's own point of view.
    pub fn remove_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let key = encode_key(room_id, requester_account_id);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let removed = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
                .map_err(StoreError::from)?;
            table
                .remove(key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

/// Trims `display_name`, then requires 1..=64 UTF-8 bytes and no control
/// characters -- `None` passes through untouched. The trimmed form (not the
/// caller's raw string) is what gets stored, so a repeat lookup always sees
/// the same canonical text a first store already normalized.
fn validate_display_name(
    display_name: Option<&str>,
) -> Result<Option<String>, RoomScopedJoinRequestError> {
    let Some(raw) = display_name else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    validate_display_name_text(trimmed)?;
    Ok(Some(trimmed.to_owned()))
}

fn validate_display_name_text(text: &str) -> Result<(), RoomScopedJoinRequestError> {
    if text.is_empty() || text.len() > MAX_DISPLAY_NAME_BYTES || text.chars().any(char::is_control)
    {
        return Err(RoomScopedJoinRequestError::InvalidDisplayName);
    }
    Ok(())
}

fn encode_key(room_id: RoomId, requester_account_id: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    key[RoomId::BYTE_LEN..].copy_from_slice(requester_account_id.as_bytes());
    key
}

/// Inclusive `(start, end)` key bounds covering exactly `room_id`'s own rows:
/// every `AccountId` is a fixed 32 bytes, so the all-zero and all-`0xFF`
/// suffixes bound every possible requester account id under this room's key
/// prefix.
fn room_prefix_range(room_id: RoomId) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    let mut start = [0_u8; KEY_BYTES];
    let mut end = [0xFF_u8; KEY_BYTES];
    start[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    end[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    (start, end)
}

fn account_id_from_key(key: &[u8]) -> Result<AccountId, RoomScopedJoinRequestError> {
    if key.len() != KEY_BYTES {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let mut account_bytes = [0_u8; AccountId::BYTE_LEN];
    account_bytes.copy_from_slice(&key[RoomId::BYTE_LEN..]);
    Ok(AccountId::from_bytes(account_bytes))
}

fn encode_value(requested_at_ms: u64, display_name: Option<&str>) -> Vec<u8> {
    let name_bytes = display_name.map(str::as_bytes).unwrap_or(&[]);
    let mut value = Vec::with_capacity(VALUE_HEADER_BYTES + name_bytes.len());
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&requested_at_ms.to_be_bytes());
    // Safe: `name_bytes.len()` is bounded by `MAX_DISPLAY_NAME_BYTES` (64)
    // via `validate_display_name` before this is ever called.
    value.push(name_bytes.len() as u8);
    value.extend_from_slice(name_bytes);
    value
}

fn decode_value(
    requester_account_id: AccountId,
    value: &[u8],
) -> Result<RoomScopedJoinRequest, RoomScopedJoinRequestError> {
    if value.len() < VALUE_HEADER_BYTES {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let version = u16::from_be_bytes(
        value[..2]
            .try_into()
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?,
    );
    if version != VALUE_VERSION {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let requested_at_ms = u64::from_be_bytes(
        value[2..10]
            .try_into()
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?,
    );
    let name_len = value[10] as usize;
    if name_len > MAX_DISPLAY_NAME_BYTES || value.len() != VALUE_HEADER_BYTES + name_len {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let display_name = if name_len == 0 {
        None
    } else {
        let text = std::str::from_utf8(&value[VALUE_HEADER_BYTES..])
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
        validate_display_name_text(text).map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
        Some(text.to_owned())
    };
    Ok(RoomScopedJoinRequest {
        requester_account_id,
        requested_at_ms,
        display_name,
    })
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    if table.len()? > MAX_ROOM_SCOPED_JOIN_REQUESTS as u64 {
        return Err(StoreError::Corrupt(
            "room-scoped join-request table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        let requester_account_id = account_id_from_key(key.value())
            .map_err(|_| StoreError::Corrupt("room-scoped join-request key is invalid"))?;
        decode_value(requester_account_id, value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped join-request value is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedJoinRequestError {
    #[error("room-scoped join request display name is invalid")]
    InvalidDisplayName,
    #[error("room {room_id:?} join-request book is full")]
    RoomQuotaExceeded { room_id: RoomId },
    #[error("room-scoped join request table is full")]
    QuotaExceeded,
    #[error("room-scoped join request table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> (RoomId, AccountId) {
        (RoomId::from_bytes([1; 32]), AccountId::from_bytes([2; 32]))
    }

    #[test]
    fn insert_then_get_round_trips_and_lists() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();

        assert_eq!(
            store.room_scoped_join_request(room_id, account_id).unwrap(),
            None
        );
        let outcome = store
            .put_room_scoped_join_request(room_id, account_id, Some("  Ada  "), 1_000)
            .unwrap();
        assert_eq!(outcome, RoomScopedJoinRequestPut::Inserted);

        let expected = RoomScopedJoinRequest {
            requester_account_id: account_id,
            requested_at_ms: 1_000,
            display_name: Some("Ada".to_owned()),
        };
        assert_eq!(
            store.room_scoped_join_request(room_id, account_id).unwrap(),
            Some(expected.clone())
        );
        assert_eq!(
            store.room_scoped_join_requests(room_id).unwrap(),
            vec![expected]
        );
    }

    #[test]
    fn a_repeat_put_refreshes_the_same_row_instead_of_duplicating() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();

        store
            .put_room_scoped_join_request(room_id, account_id, Some("Ada"), 1_000)
            .unwrap();
        let outcome = store
            .put_room_scoped_join_request(room_id, account_id, Some("Ada Lovelace"), 2_000)
            .unwrap();
        assert_eq!(outcome, RoomScopedJoinRequestPut::Refreshed);

        let requests = store.room_scoped_join_requests(room_id).unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].requested_at_ms, 2_000);
        assert_eq!(requests[0].display_name.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn requests_list_oldest_first_then_by_account_id() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([9; 32]);
        let early_high = AccountId::from_bytes([0xFF; 32]);
        let early_low = AccountId::from_bytes([0x01; 32]);
        let late = AccountId::from_bytes([0x50; 32]);

        store
            .put_room_scoped_join_request(room_id, late, None, 2_000)
            .unwrap();
        store
            .put_room_scoped_join_request(room_id, early_high, None, 1_000)
            .unwrap();
        store
            .put_room_scoped_join_request(room_id, early_low, None, 1_000)
            .unwrap();

        let requests = store.room_scoped_join_requests(room_id).unwrap();
        let ordered: Vec<AccountId> = requests.iter().map(|r| r.requester_account_id).collect();
        assert_eq!(ordered, vec![early_low, early_high, late]);
    }

    #[test]
    fn remove_deletes_and_a_second_remove_returns_false() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        store
            .put_room_scoped_join_request(room_id, account_id, None, 1_000)
            .unwrap();

        assert!(
            store
                .remove_room_scoped_join_request(room_id, account_id)
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_join_request(room_id, account_id).unwrap(),
            None
        );
        assert!(
            !store
                .remove_room_scoped_join_request(room_id, account_id)
                .unwrap()
        );
    }

    #[test]
    fn distinct_rooms_do_not_share_a_quota_view() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([7; 32]);
        let other_room_id = RoomId::from_bytes([8; 32]);
        let account_id = AccountId::from_bytes([3; 32]);

        store
            .put_room_scoped_join_request(room_id, account_id, None, 1_000)
            .unwrap();
        assert_eq!(
            store.room_scoped_join_requests(other_room_id).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn per_room_quota_is_enforced_and_does_not_block_a_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([4; 32]);

        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            let mut bytes = [0_u8; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            let account_id = AccountId::from_bytes(bytes);
            store
                .put_room_scoped_join_request(room_id, account_id, None, 1_000)
                .unwrap();
        }

        // Refreshing an already-stored row never trips the per-room bound.
        let first = AccountId::from_bytes({
            let mut bytes = [0_u8; 32];
            bytes[..8].copy_from_slice(&0_u64.to_be_bytes());
            bytes
        });
        assert_eq!(
            store
                .put_room_scoped_join_request(room_id, first, None, 2_000)
                .unwrap(),
            RoomScopedJoinRequestPut::Refreshed
        );

        // A genuinely new row past the bound is refused.
        let overflow_account_id = AccountId::from_bytes([0xAA; 32]);
        assert!(matches!(
            store.put_room_scoped_join_request(room_id, overflow_account_id, None, 1_000),
            Err(RoomScopedJoinRequestError::RoomQuotaExceeded { room_id: refused_room_id })
                if refused_room_id == room_id
        ));
    }

    #[test]
    fn display_name_validation_trims_rejects_empty_long_and_control_characters() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();

        assert!(matches!(
            store.put_room_scoped_join_request(room_id, account_id, Some("   "), 1_000),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        assert!(matches!(
            store.put_room_scoped_join_request(
                room_id,
                account_id,
                Some(&"a".repeat(MAX_DISPLAY_NAME_BYTES + 1)),
                1_000
            ),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        assert!(matches!(
            store.put_room_scoped_join_request(room_id, account_id, Some("a\u{0007}b"), 1_000),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        // Exactly the bound, after trimming, is accepted.
        let exact = "a".repeat(MAX_DISPLAY_NAME_BYTES);
        store
            .put_room_scoped_join_request(room_id, account_id, Some(&exact), 1_000)
            .unwrap();
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .and_then(|request| request.display_name),
            Some(exact)
        );
    }
}
