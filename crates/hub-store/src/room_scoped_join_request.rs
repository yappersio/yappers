//! Device-local pending join-request book for the scoped protocol (ADR 0055
//! plan slice S25b1, owner decision 23): while a Space's join policy is
//! `APPROVAL`, or a join link asks for approval (6e E1), the device a
//! non-member's join dials stores that request here, bound per room, until a
//! member holding the invite permission approves or denies it. Nothing here
//! is a signed operation -- the owner decision explicitly rejects a request
//! carrier in the Space scope, since a non-member authors nothing there. The
//! device that stores a request relays it to the other devices holding the
//! invite permission it holds sessions with (6e E1, R-SPACE-3), which merge
//! it here ([`Store::merge_room_scoped_join_request`]): each copy is local
//! bookkeeping, and an approval is an ordinary invite in the Space's
//! governance, so no copy needs reconciling with another.
//!
//! Keyed by `(room_id, requester_account_id)`, so a requester has at most one
//! pending request per room: a repeat request refreshes the same row's time,
//! self-asserted name and note rather than accumulating duplicates. `hub-app`'s
//! `scoped_room::join_request` module is the use-case layer on top of this
//! table: it resolves the Space's current join policy and membership before
//! ever calling [`Store::put_room_scoped_join_request`], so this table itself
//! only ever enforces what it *can* verify on its own -- display-name and
//! note shape and the two bounded quotas below.
//!
//! A row's value is its version, time and length-prefixed display name, then
//! (version 2, 6e E1) a presence byte and the join link the request came
//! through, followed by the note (a 2-byte length, then its bytes) only when
//! it has one. A version 1 row, written before join links, has no link and
//! still reads. TH-36: a version 3 row is the request as its requester's
//! device signed it ([`SignedRoomJoinLinkRequest`], canonical), which a relay
//! carries verbatim; a version 1 or 2 row, stored before requests were
//! signed, still reads, stays in its book and is never relayed.
//!
//! TH-36: a denial leaves a version 4 row in place of the request -- the link
//! it came through and the signed time of the request denied
//! ([`RoomScopedJoinDenial`]) -- so a signed request of that account and link
//! no later than it, relayed again, is refused by its signed time alone. A
//! denial row is no pending request: no listing shows it. It counts toward
//! the quotas, and a new row in a full book takes the place of the room's
//! oldest denial.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
    limits::ROOM_SCOPED_JOIN_LINK_NOTE_BYTES,
    room_join_link::SignedRoomJoinLinkRequest,
    room_scoped_session::is_join_link_note,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
const VALUE_VERSION: u16 = 2;
/// A row written before join links: no presence byte, no link.
const VALUE_VERSION_WITHOUT_LINK: u16 = 1;
/// TH-36: a row holding the request as its requester signed it.
const VALUE_VERSION_SIGNED: u16 = 3;
/// TH-36: a row holding a denial: the link, then the signed time denied.
const VALUE_VERSION_DENIED: u16 = 4;
/// version(2) + requested_at_ms(8) + display_name length prefix(1).
const VALUE_HEADER_BYTES: usize = 2 + 8 + 1;
/// The note's length prefix, present only with a note.
const NOTE_PREFIX_BYTES: usize = 2;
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
    /// 6e E1: the join link the request came through, which the device that
    /// first stored it checked the requester holds.
    pub link_operation_id: Option<RoomOperationId>,
    pub display_name: Option<String>,
    /// The requester's optional, self-asserted note to whoever decides.
    pub note: Option<String>,
    /// TH-36: the request as its requester's device signed it, which a relay
    /// carries verbatim; `None` for a row stored before requests were
    /// signed, which stays in the book but is never relayed.
    pub signed: Option<Box<SignedRoomJoinLinkRequest>>,
}

/// TH-36: a denial a book holds for one requester (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedJoinDenial {
    /// The join link the denied request came through.
    pub link_operation_id: Option<RoomOperationId>,
    /// The signed time of the request denied.
    pub denied_through_ms: u64,
}

impl RoomScopedJoinDenial {
    /// Whether a request through `link_operation_id`, signed at
    /// `requested_at_ms`, is one this denial covers.
    #[must_use]
    pub fn covers(&self, link_operation_id: Option<RoomOperationId>, requested_at_ms: u64) -> bool {
        self.link_operation_id == link_operation_id && requested_at_ms <= self.denied_through_ms
    }
}

/// One row: a pending request, or a denial in its place.
enum StoredRow {
    Request(RoomScopedJoinRequest),
    Denied(RoomScopedJoinDenial),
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
    /// `requested_at_ms`/`display_name`/`note` -- never a second row for the
    /// same key. `display_name` is trimmed and validated (UTF-8, 1..=64 bytes
    /// after trimming, no control characters) before anything is written;
    /// an invalid name fails the whole call without touching any existing
    /// row. `note` is trimmed, an empty one stored as none, and otherwise
    /// held to [`is_join_link_note`] the same way. The two quotas below are enforced only when this call would add
    /// a genuinely new row: a refresh of an already-stored request never
    /// fails on either bound.
    pub fn put_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        display_name: Option<&str>,
        note: Option<&str>,
        link_operation_id: Option<RoomOperationId>,
        requested_at_ms: u64,
    ) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
        let display_name = validate_display_name(display_name)?;
        let note = validate_note(note)?;
        let key = encode_key(room_id, requester_account_id);
        let value = encode_value(
            requested_at_ms,
            display_name.as_deref(),
            link_operation_id,
            note,
        );
        self.write_join_request(room_id, &key, &value, |_| true)
            .map(|written| written.unwrap_or(RoomScopedJoinRequestPut::Refreshed))
    }

    /// TH-36: stores `request`, as its requester's device signed it (the
    /// caller checked the signatures), in place of any request of the same
    /// requester: the signed form of [`Self::put_room_scoped_join_request`],
    /// with the same quotas. A request of another room, or of no request's
    /// shape, is refused, and so is one a held denial covers
    /// ([`RoomScopedJoinRequestError::Denied`]).
    pub fn put_signed_room_scoped_join_request(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
    ) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
        let value = encode_signed_value(room_id, request)?;
        let requester_account_id = request.statement.requester_account_id;
        let key = encode_key(room_id, requester_account_id);
        let link = Some(request.statement.link_operation_id);
        let incoming = request.statement.requested_at_ms;
        self.write_join_request(room_id, &key, &value, |stored| {
            !matches!(
                decode_row(requester_account_id, stored),
                Ok(StoredRow::Denied(denial)) if denial.covers(link, incoming)
            )
        })?
        .ok_or(RoomScopedJoinRequestError::Denied)
    }

    /// 6e E1 (R-SPACE-3): keeps `request`, relayed by another device holding
    /// the invite permission (TH-36: signed by its requester, which the
    /// caller checked), unless this book holds the same requester's request
    /// as new or newer, or a denial that covers it. Whether the book changed.
    /// The quotas hold as for [`Self::put_room_scoped_join_request`].
    pub fn merge_room_scoped_join_request(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let value = encode_signed_value(room_id, request)?;
        let requester_account_id = request.statement.requester_account_id;
        let key = encode_key(room_id, requester_account_id);
        let incoming = request.statement.requested_at_ms;
        let link = Some(request.statement.link_operation_id);
        let written =
            self.write_join_request(room_id, &key, &value, |stored| {
                match decode_row(requester_account_id, stored) {
                    Ok(StoredRow::Request(stored)) => stored.requested_at_ms < incoming,
                    Ok(StoredRow::Denied(denial)) => !denial.covers(link, incoming),
                    Err(_) => false,
                }
            })?;
        Ok(written.is_some())
    }

    /// TH-36: denies `room_id`'s request from `requester_account_id` through
    /// `link_operation_id`, signed at `denied_through_ms`: a pending request
    /// of that requester no later than it gives way to the denial, which the
    /// book then holds so the same request, relayed again, is refused. A
    /// newer pending request stands, and a held denial of the same link
    /// covering as much stands as it is. Whether a pending request was
    /// removed. In a full book the denial takes the room's oldest denial's
    /// place, or is not kept when there is none.
    pub fn deny_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        link_operation_id: Option<RoomOperationId>,
        denied_through_ms: u64,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let key = encode_key(room_id, requester_account_id);
        let value = encode_denial(RoomScopedJoinDenial {
            link_operation_id,
            denied_through_ms,
        });
        let mut removed_request = false;
        let written = self.write_join_request(room_id, &key, &value, |stored| {
            match decode_row(requester_account_id, stored) {
                Ok(StoredRow::Request(stored)) => {
                    removed_request = stored.requested_at_ms <= denied_through_ms;
                    removed_request
                }
                Ok(StoredRow::Denied(held)) => !held.covers(link_operation_id, denied_through_ms),
                Err(_) => {
                    removed_request = true;
                    true
                }
            }
        });
        match written {
            Ok(_) => Ok(removed_request),
            Err(
                RoomScopedJoinRequestError::QuotaExceeded
                | RoomScopedJoinRequestError::RoomQuotaExceeded { .. },
            ) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// TH-36: the denial `room_id`'s book holds for `requester_account_id`,
    /// if any.
    pub fn room_scoped_join_denial(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<Option<RoomScopedJoinDenial>, RoomScopedJoinRequestError> {
        Ok(
            match self.room_scoped_join_row(room_id, requester_account_id)? {
                Some(StoredRow::Denied(denial)) => Some(denial),
                _ => None,
            },
        )
    }

    fn room_scoped_join_row(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<Option<StoredRow>, RoomScopedJoinRequestError> {
        let key = encode_key(room_id, requester_account_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
            .map_err(StoreError::from)?;
        table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_row(requester_account_id, value.value()))
            .transpose()
    }

    /// Writes `value` under `key`: a new row within the quotas, or in place
    /// of the stored one when `replace` lets it. `None` when nothing was
    /// written.
    fn write_join_request(
        &self,
        room_id: RoomId,
        key: &[u8; KEY_BYTES],
        value: &[u8],
        replace: impl FnOnce(&[u8]) -> bool,
    ) -> Result<Option<RoomScopedJoinRequestPut>, RoomScopedJoinRequestError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let outcome = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)
                .map_err(StoreError::from)?;
            let existing = match table.get(key.as_slice()).map_err(StoreError::from)? {
                Some(stored) if !replace(stored.value()) => return Ok(None),
                Some(_) => true,
                None => false,
            };
            if !existing {
                let total = table.len().map_err(StoreError::from)?;
                let (start, end) = room_prefix_range(room_id);
                let mut per_room: u64 = 0;
                // TH-36: the room's oldest denial, which a new row in a full
                // book replaces.
                let mut oldest_denial: Option<(u64, Vec<u8>)> = None;
                for entry in table
                    .range(start.as_slice()..=end.as_slice())
                    .map_err(StoreError::from)?
                {
                    let (stored_key, stored) = entry.map_err(StoreError::from)?;
                    per_room += 1;
                    if let Ok(account) = account_id_from_key(stored_key.value())
                        && let Ok(StoredRow::Denied(denial)) = decode_row(account, stored.value())
                        && oldest_denial
                            .as_ref()
                            .is_none_or(|(through, _)| denial.denied_through_ms < *through)
                    {
                        oldest_denial =
                            Some((denial.denied_through_ms, stored_key.value().to_vec()));
                    }
                }
                let room_full = per_room >= MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM as u64;
                let store_full = total >= MAX_ROOM_SCOPED_JOIN_REQUESTS as u64;
                if room_full || store_full {
                    let Some((_, oldest)) = oldest_denial else {
                        return Err(if room_full {
                            RoomScopedJoinRequestError::RoomQuotaExceeded { room_id }
                        } else {
                            RoomScopedJoinRequestError::QuotaExceeded
                        });
                    };
                    table.remove(oldest.as_slice()).map_err(StoreError::from)?;
                }
            }
            table
                .insert(key.as_slice(), value)
                .map_err(StoreError::from)?;
            if existing {
                RoomScopedJoinRequestPut::Refreshed
            } else {
                RoomScopedJoinRequestPut::Inserted
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(Some(outcome))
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
            if let StoredRow::Request(request) = decode_row(requester_account_id, value.value())? {
                requests.push(request);
            }
        }
        requests.sort_by(|a, b| {
            a.requested_at_ms
                .cmp(&b.requested_at_ms)
                .then_with(|| a.requester_account_id.cmp(&b.requester_account_id))
        });
        Ok(requests)
    }

    /// `room_id`'s pending request from `requester_account_id`, or `None` if
    /// it holds none (never requested, already resolved, refused before
    /// ever being stored, or denied).
    pub fn room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<Option<RoomScopedJoinRequest>, RoomScopedJoinRequestError> {
        Ok(
            match self.room_scoped_join_row(room_id, requester_account_id)? {
                Some(StoredRow::Request(request)) => Some(request),
                _ => None,
            },
        )
    }

    /// Removes `room_id`'s row for `requester_account_id`: its pending
    /// request, once approved or resolved, or a denial the requester's
    /// membership makes moot. Whether a pending request was removed --
    /// `false` (never an error) when there was none, so approving an
    /// already-resolved request is idempotent from this table's own point of
    /// view.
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
                .is_some_and(|stored| {
                    !matches!(
                        decode_row(requester_account_id, stored.value()),
                        Ok(StoredRow::Denied(_))
                    )
                })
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

/// Trims `note`; an empty one is none, any other must pass [`is_join_link_note`].
fn validate_note(note: Option<&str>) -> Result<Option<&str>, RoomScopedJoinRequestError> {
    match note.map(str::trim) {
        None | Some("") => Ok(None),
        Some(note) if is_join_link_note(note) => Ok(Some(note)),
        Some(_) => Err(RoomScopedJoinRequestError::InvalidNote),
    }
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

fn encode_value(
    requested_at_ms: u64,
    display_name: Option<&str>,
    link_operation_id: Option<RoomOperationId>,
    note: Option<&str>,
) -> Vec<u8> {
    let name_bytes = display_name.map(str::as_bytes).unwrap_or(&[]);
    let note_bytes = note.map(str::as_bytes);
    let mut value = Vec::with_capacity(
        VALUE_HEADER_BYTES
            + name_bytes.len()
            + 1
            + RoomOperationId::BYTE_LEN
            + note_bytes.map_or(0, |note| NOTE_PREFIX_BYTES + note.len()),
    );
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&requested_at_ms.to_be_bytes());
    // Safe: `name_bytes.len()` is bounded by `MAX_DISPLAY_NAME_BYTES` (64)
    // via `validate_display_name` before this is ever called.
    value.push(name_bytes.len() as u8);
    value.extend_from_slice(name_bytes);
    match link_operation_id {
        Some(link) => {
            value.push(1);
            value.extend_from_slice(link.as_bytes());
        }
        None => value.push(0),
    }
    if let Some(note_bytes) = note_bytes {
        // Safe: `validate_note` bounds the note to
        // `ROOM_SCOPED_JOIN_LINK_NOTE_BYTES` (1,024).
        value.extend_from_slice(&(note_bytes.len() as u16).to_be_bytes());
        value.extend_from_slice(note_bytes);
    }
    value
}

/// A version 4 row: its version, the denial's time, a presence byte and the
/// link when present.
fn encode_denial(denial: RoomScopedJoinDenial) -> Vec<u8> {
    let mut value = Vec::with_capacity(2 + 8 + 1 + RoomOperationId::BYTE_LEN);
    value.extend_from_slice(&VALUE_VERSION_DENIED.to_be_bytes());
    value.extend_from_slice(&denial.denied_through_ms.to_be_bytes());
    match denial.link_operation_id {
        Some(link) => {
            value.push(1);
            value.extend_from_slice(link.as_bytes());
        }
        None => value.push(0),
    }
    value
}

/// A version 4 row's denial, after its version.
fn decode_denial(body: &[u8]) -> Result<RoomScopedJoinDenial, RoomScopedJoinRequestError> {
    let (through, rest) = body
        .split_first_chunk::<8>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    let (link_operation_id, rest) = decode_link(rest)?;
    if !rest.is_empty() {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    Ok(RoomScopedJoinDenial {
        link_operation_id,
        denied_through_ms: u64::from_be_bytes(*through),
    })
}

/// Any row: a request of any version, or a denial.
fn decode_row(
    requester_account_id: AccountId,
    value: &[u8],
) -> Result<StoredRow, RoomScopedJoinRequestError> {
    let (version, body) = value
        .split_first_chunk::<2>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    if u16::from_be_bytes(*version) == VALUE_VERSION_DENIED {
        return decode_denial(body).map(StoredRow::Denied);
    }
    decode_value(requester_account_id, value).map(StoredRow::Request)
}

/// A version 3 row: its version, then `request` in its canonical form.
fn encode_signed_value(
    room_id: RoomId,
    request: &SignedRoomJoinLinkRequest,
) -> Result<Vec<u8>, RoomScopedJoinRequestError> {
    if request.statement.room_id != room_id {
        return Err(RoomScopedJoinRequestError::InvalidRequest);
    }
    let body =
        encode_canonical_body(request).map_err(|_| RoomScopedJoinRequestError::InvalidRequest)?;
    let mut value = Vec::with_capacity(2 + body.len());
    value.extend_from_slice(&VALUE_VERSION_SIGNED.to_be_bytes());
    value.extend_from_slice(&body);
    Ok(value)
}

/// A version 3 row's request, which must be `requester_account_id`'s.
fn decode_signed_value(
    requester_account_id: AccountId,
    body: &[u8],
) -> Result<RoomScopedJoinRequest, RoomScopedJoinRequestError> {
    let signed = decode_canonical_body::<SignedRoomJoinLinkRequest>(body)
        .map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
    let statement = &signed.statement;
    if statement.requester_account_id != requester_account_id {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    Ok(RoomScopedJoinRequest {
        requester_account_id,
        requested_at_ms: statement.requested_at_ms,
        link_operation_id: Some(statement.link_operation_id),
        display_name: statement
            .display_name
            .as_ref()
            .map(|name| name.as_str().to_owned()),
        note: statement.note.as_ref().map(|note| note.as_str().to_owned()),
        signed: Some(Box::new(signed)),
    })
}

fn decode_value(
    requester_account_id: AccountId,
    value: &[u8],
) -> Result<RoomScopedJoinRequest, RoomScopedJoinRequestError> {
    let (version, body) = value
        .split_first_chunk::<2>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    let version = u16::from_be_bytes(*version);
    if version == VALUE_VERSION_SIGNED {
        return decode_signed_value(requester_account_id, body);
    }
    if value.len() < VALUE_HEADER_BYTES {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    if version != VALUE_VERSION && version != VALUE_VERSION_WITHOUT_LINK {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let requested_at_ms = u64::from_be_bytes(
        value[2..10]
            .try_into()
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?,
    );
    let name_len = value[10] as usize;
    let name_end = VALUE_HEADER_BYTES + name_len;
    if name_len > MAX_DISPLAY_NAME_BYTES || value.len() < name_end {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let display_name = if name_len == 0 {
        None
    } else {
        let text = std::str::from_utf8(&value[VALUE_HEADER_BYTES..name_end])
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
        validate_display_name_text(text).map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
        Some(text.to_owned())
    };
    let (link_operation_id, rest) = if version == VALUE_VERSION_WITHOUT_LINK {
        (None, &value[name_end..])
    } else {
        decode_link(&value[name_end..])?
    };
    Ok(RoomScopedJoinRequest {
        requester_account_id,
        requested_at_ms,
        link_operation_id,
        display_name,
        note: decode_note(rest)?,
        signed: None,
    })
}

/// A version 2 row's link: its presence byte, then the link's id when
/// present, and the bytes after it.
fn decode_link(
    rest: &[u8],
) -> Result<(Option<RoomOperationId>, &[u8]), RoomScopedJoinRequestError> {
    match rest.split_first() {
        Some((0, rest)) => Ok((None, rest)),
        Some((1, rest)) => {
            let (link, rest) = rest
                .split_first_chunk::<{ RoomOperationId::BYTE_LEN }>()
                .ok_or(RoomScopedJoinRequestError::Corrupt)?;
            if link == &[0; 32] {
                return Err(RoomScopedJoinRequestError::Corrupt);
            }
            Ok((Some(RoomOperationId::from_bytes(*link)), rest))
        }
        _ => Err(RoomScopedJoinRequestError::Corrupt),
    }
}

/// The bytes after the display name: none for a row without a note, else
/// exactly one length-prefixed, well-shaped note.
fn decode_note(rest: &[u8]) -> Result<Option<String>, RoomScopedJoinRequestError> {
    if rest.is_empty() {
        return Ok(None);
    }
    let (prefix, note) = rest
        .split_first_chunk::<NOTE_PREFIX_BYTES>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    let note_len = usize::from(u16::from_be_bytes(*prefix));
    if note_len > ROOM_SCOPED_JOIN_LINK_NOTE_BYTES || note.len() != note_len {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    let note = std::str::from_utf8(note).map_err(|_| RoomScopedJoinRequestError::Corrupt)?;
    if !is_join_link_note(note) {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    Ok(Some(note.to_owned()))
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
        decode_row(requester_account_id, value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped join-request value is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedJoinRequestError {
    #[error("room-scoped join request display name is invalid")]
    InvalidDisplayName,
    #[error("room-scoped join request note is invalid")]
    InvalidNote,
    /// TH-36: a signed request of another room, or of no request's shape.
    #[error("room-scoped signed join request is invalid")]
    InvalidRequest,
    /// TH-36: a signed request a denial this book holds covers.
    #[error("room-scoped join request was denied")]
    Denied,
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
            .put_room_scoped_join_request(room_id, account_id, Some("  Ada  "), None, None, 1_000)
            .unwrap();
        assert_eq!(outcome, RoomScopedJoinRequestPut::Inserted);

        let expected = RoomScopedJoinRequest {
            requester_account_id: account_id,
            requested_at_ms: 1_000,
            link_operation_id: None,
            display_name: Some("Ada".to_owned()),
            note: None,
            signed: None,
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
            .put_room_scoped_join_request(room_id, account_id, Some("Ada"), None, None, 1_000)
            .unwrap();
        let outcome = store
            .put_room_scoped_join_request(
                room_id,
                account_id,
                Some("Ada Lovelace"),
                None,
                None,
                2_000,
            )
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
            .put_room_scoped_join_request(room_id, late, None, None, None, 2_000)
            .unwrap();
        store
            .put_room_scoped_join_request(room_id, early_high, None, None, None, 1_000)
            .unwrap();
        store
            .put_room_scoped_join_request(room_id, early_low, None, None, None, 1_000)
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
            .put_room_scoped_join_request(room_id, account_id, None, None, None, 1_000)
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
            .put_room_scoped_join_request(room_id, account_id, None, None, None, 1_000)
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
                .put_room_scoped_join_request(room_id, account_id, None, None, None, 1_000)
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
                .put_room_scoped_join_request(room_id, first, None, None, None, 2_000)
                .unwrap(),
            RoomScopedJoinRequestPut::Refreshed
        );

        // A genuinely new row past the bound is refused.
        let overflow_account_id = AccountId::from_bytes([0xAA; 32]);
        assert!(matches!(
            store.put_room_scoped_join_request(room_id, overflow_account_id, None, None, None, 1_000),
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
            store.put_room_scoped_join_request(room_id, account_id, Some("   "), None, None, 1_000),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        assert!(matches!(
            store.put_room_scoped_join_request(
                room_id,
                account_id,
                Some(&"a".repeat(MAX_DISPLAY_NAME_BYTES + 1)),
                None,
                None,
                1_000
            ),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        assert!(matches!(
            store.put_room_scoped_join_request(
                room_id,
                account_id,
                Some("a\u{0007}b"),
                None,
                None,
                1_000
            ),
            Err(RoomScopedJoinRequestError::InvalidDisplayName)
        ));
        // Exactly the bound, after trimming, is accepted.
        let exact = "a".repeat(MAX_DISPLAY_NAME_BYTES);
        store
            .put_room_scoped_join_request(room_id, account_id, Some(&exact), None, None, 1_000)
            .unwrap();
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .and_then(|request| request.display_name),
            Some(exact)
        );
    }

    #[test]
    fn a_note_is_trimmed_stored_refreshed_and_cleared() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let note_of = |store: &Store| {
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .and_then(|request| request.note)
        };

        store
            .put_room_scoped_join_request(
                room_id,
                account_id,
                Some("Ada"),
                Some("  Hi,\nAda sent me  "),
                None,
                1_000,
            )
            .unwrap();
        assert_eq!(note_of(&store).as_deref(), Some("Hi,\nAda sent me"));

        store
            .put_room_scoped_join_request(room_id, account_id, None, Some("Second"), None, 2_000)
            .unwrap();
        let requests = store.room_scoped_join_requests(room_id).unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].display_name, None);
        assert_eq!(requests[0].note.as_deref(), Some("Second"));

        // A blank note is no note.
        store
            .put_room_scoped_join_request(room_id, account_id, None, Some("   "), None, 3_000)
            .unwrap();
        assert_eq!(note_of(&store), None);
    }

    /// 6e E1: a row names the join link its request came through; a row
    /// written before join links, version 1, still reads, with no link.
    #[test]
    fn a_stored_join_request_without_a_link_still_reads() {
        let account_id = AccountId::from_bytes([2; 32]);
        let mut legacy = vec![0, 1];
        legacy.extend_from_slice(&1_000_u64.to_be_bytes());
        legacy.push(3);
        legacy.extend_from_slice(b"Ada");
        let request = decode_value(account_id, &legacy).unwrap();
        assert_eq!(request.display_name.as_deref(), Some("Ada"));
        assert_eq!(request.link_operation_id, None);
        assert_eq!(request.note, None);
        legacy.extend_from_slice(&[0, 2, b'H', b'i']);
        assert_eq!(
            decode_value(account_id, &legacy).unwrap().note.as_deref(),
            Some("Hi")
        );

        let link = RoomOperationId::from_bytes([7; 32]);
        let linked = encode_value(1_000, Some("Ada"), Some(link), None);
        let mut expected = vec![0, 2];
        expected.extend_from_slice(&1_000_u64.to_be_bytes());
        expected.push(3);
        expected.extend_from_slice(b"Ada");
        expected.push(1);
        expected.extend_from_slice(&[7; 32]);
        assert_eq!(linked, expected);
        assert_eq!(
            decode_value(account_id, &linked).unwrap().link_operation_id,
            Some(link)
        );
        // A zero link id, or an unknown presence byte, is corrupt.
        let mut zero = linked.clone();
        zero[VALUE_HEADER_BYTES + 3 + 1..].fill(0);
        let mut unknown = linked;
        unknown[VALUE_HEADER_BYTES + 3] = 2;
        for broken in [zero, unknown] {
            assert!(matches!(
                decode_value(account_id, &broken),
                Err(RoomScopedJoinRequestError::Corrupt)
            ));
        }
    }

    #[test]
    fn a_row_without_a_note_ends_after_its_link() {
        let account_id = AccountId::from_bytes([2; 32]);
        let with_note = encode_value(1_000, None, None, Some("Hi"));
        assert_eq!(&with_note[VALUE_HEADER_BYTES..], [0, 0, 2, b'H', b'i']);
        assert_eq!(
            decode_value(account_id, &with_note)
                .unwrap()
                .note
                .as_deref(),
            Some("Hi")
        );
        // A note cut short, or with a byte past it, is corrupt.
        let mut overlong = with_note.clone();
        overlong.push(0);
        for broken in [&with_note[..with_note.len() - 1], overlong.as_slice()] {
            assert!(matches!(
                decode_value(account_id, broken),
                Err(RoomScopedJoinRequestError::Corrupt)
            ));
        }
    }

    #[test]
    fn note_validation_rejects_control_characters_and_overlong_notes() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        for note in [
            "a\u{0007}b".to_owned(),
            "a".repeat(hub_core::limits::ROOM_SCOPED_JOIN_LINK_NOTE_CHARS + 1),
        ] {
            assert!(matches!(
                store.put_room_scoped_join_request(
                    room_id,
                    account_id,
                    None,
                    Some(&note),
                    None,
                    1_000
                ),
                Err(RoomScopedJoinRequestError::InvalidNote)
            ));
        }
        assert_eq!(
            store.room_scoped_join_request(room_id, account_id).unwrap(),
            None
        );
    }

    /// TH-36: a request shaped as its requester would sign it. The store
    /// keeps its shape only; the signatures are the caller's to check.
    fn signed(
        room_id: RoomId,
        account_id: AccountId,
        requested_at_ms: u64,
        name: &str,
    ) -> SignedRoomJoinLinkRequest {
        use hub_core::{
            bounded::{BoundedBytes, BoundedString, BoundedVec},
            governance::{
                DeviceAuthorizedPayload, GovernanceOpIdBody, RootGovernanceEnvelope,
                RootGovernanceUnsigned,
            },
            ids::{DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId},
            room_join_link::RoomJoinLinkRequestStatement,
            wire::{
                Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion,
                X25519PublicKey,
            },
        };
        let device_id = DeviceId::from_bytes([9; 32]);
        let payload = encode_canonical_body(&DeviceAuthorizedPayload {
            version: WireVersion::new(),
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([10; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([11; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([12; 32]),
            mailbox_inbox_id: MailboxInboxId::from_bytes([13; 32]),
        })
        .unwrap();
        SignedRoomJoinLinkRequest {
            statement: RoomJoinLinkRequestStatement {
                version: WireVersion::new(),
                room_id,
                requester_account_id: account_id,
                device_id,
                device_generation: 1,
                link_operation_id: RoomOperationId::from_bytes([7; 32]),
                requested_at_ms,
                display_name: Some(BoundedString::new(name.to_owned()).unwrap()),
                note: None,
            },
            device_signature: Ed25519Signature::from_bytes([14; 64]),
            device_authorization: RootGovernanceEnvelope::Root(
                hub_core::governance::GovernanceEnvelopeFields {
                    version: WireVersion::new(),
                    unsigned: RootGovernanceUnsigned {
                        version: WireVersion::new(),
                        governance_op_id: GovernanceOpId::from_bytes([15; 32]),
                        id_body: GovernanceOpIdBody {
                            version: WireVersion::new(),
                            account_id,
                            parents: BoundedVec::new(Vec::new()).unwrap(),
                            logical_height: 1,
                            action_kind: GovernanceActionKind::AUTHORIZE,
                            action_schema_version: 1,
                            action_payload: BoundedBytes::new(payload).unwrap(),
                        },
                    },
                    root_signature: Ed25519Signature::from_bytes([16; 64]),
                },
            ),
        }
    }

    /// TH-36: a signed request reads back with its signature, and one of
    /// another room is refused.
    #[test]
    fn a_signed_request_keeps_its_signature_and_only_its_room_takes_it() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let request = signed(room_id, account_id, 2_000, "Ada");
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(room_id, &request)
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        let stored = store
            .room_scoped_join_request(room_id, account_id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.requested_at_ms, 2_000);
        assert_eq!(stored.display_name.as_deref(), Some("Ada"));
        assert_eq!(stored.signed.as_deref(), Some(&request));
        assert!(matches!(
            store.put_signed_room_scoped_join_request(RoomId::from_bytes([3; 32]), &request),
            Err(RoomScopedJoinRequestError::InvalidRequest)
        ));
    }

    /// 6e E1 (R-SPACE-3): a relayed request is kept unless the book holds
    /// the same requester's as new or newer, and a relayed denial removes
    /// only a request made no later than the denied one.
    #[test]
    fn relayed_requests_merge_by_time_and_denials_spare_newer_ones() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let relayed =
            |requested_at_ms, name: &str| signed(room_id, account_id, requested_at_ms, name);
        assert!(
            store
                .merge_room_scoped_join_request(room_id, &relayed(2_000, "Ada"))
                .unwrap()
        );
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &relayed(1_000, "Old"))
                .unwrap()
        );
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &relayed(2_000, "Same"))
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .and_then(|stored| stored.signed),
            Some(Box::new(relayed(2_000, "Ada")))
        );
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        assert!(
            !store
                .deny_room_scoped_join_request(room_id, account_id, link, 1_999)
                .unwrap()
        );
        assert!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .is_some(),
            "a newer request stands"
        );
        assert!(
            store
                .deny_room_scoped_join_request(room_id, account_id, link, 2_000)
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_join_request(room_id, account_id).unwrap(),
            None
        );
    }

    /// TH-36: a denial stays in the book: the denied request, relayed or put
    /// again, is refused by its signed time; a later one, or one through
    /// another link, is taken. No listing shows the denial, and a full book
    /// gives its oldest denial's place to a new request.
    #[test]
    fn a_denial_refuses_its_request_again_and_yields_a_full_book() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        let denied = signed(room_id, account_id, 2_000, "Ada");
        store
            .merge_room_scoped_join_request(room_id, &denied)
            .unwrap();
        assert!(
            store
                .deny_room_scoped_join_request(room_id, account_id, link, 2_000)
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_join_denial(room_id, account_id).unwrap(),
            Some(RoomScopedJoinDenial {
                link_operation_id: link,
                denied_through_ms: 2_000
            })
        );
        assert!(store.room_scoped_join_requests(room_id).unwrap().is_empty());
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &denied)
                .unwrap()
        );
        assert!(matches!(
            store.put_signed_room_scoped_join_request(room_id, &denied),
            Err(RoomScopedJoinRequestError::Denied)
        ));
        let mut elsewhere = signed(room_id, account_id, 1_500, "Ada");
        elsewhere.statement.link_operation_id = RoomOperationId::from_bytes([8; 32]);
        assert!(
            store
                .merge_room_scoped_join_request(room_id, &elsewhere)
                .unwrap()
        );
        store
            .deny_room_scoped_join_request(
                room_id,
                account_id,
                Some(RoomOperationId::from_bytes([8; 32])),
                1_500,
            )
            .unwrap();
        let later = signed(room_id, account_id, 2_001, "Ada");
        assert!(
            store
                .merge_room_scoped_join_request(room_id, &later)
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .map(|request| request.requested_at_ms),
            Some(2_001)
        );

        // A book full of denials takes a new request in its oldest denial's
        // place.
        let other_room = RoomId::from_bytes([9; 32]);
        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            let mut bytes = [0_u8; 32];
            bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            store
                .deny_room_scoped_join_request(
                    other_room,
                    AccountId::from_bytes(bytes),
                    link,
                    1_000 + index as u64,
                )
                .unwrap();
        }
        let newcomer = AccountId::from_bytes([0xee; 32]);
        assert_eq!(
            store
                .put_room_scoped_join_request(other_room, newcomer, None, None, link, 5_000)
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        let mut first = [0_u8; 32];
        first[..8].copy_from_slice(&1_u64.to_be_bytes());
        assert_eq!(
            store
                .room_scoped_join_denial(other_room, AccountId::from_bytes(first))
                .unwrap(),
            None,
            "the oldest denial gave way"
        );
    }
}
