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
//! pending request per room: a repeat request replaces the same row rather
//! than accumulating duplicates. `hub-app`'s `scoped_room::join_request`
//! module is the use-case layer on top of this table: it resolves the
//! Space's current join policy and membership, and checks the request's
//! signatures, before ever calling
//! [`Store::put_signed_room_scoped_join_request`], so this table itself only
//! ever enforces what it *can* verify on its own -- the request's shape and
//! the two bounded quotas below.
//!
//! TH-36: a request row, version 3, is the request as its requester's device
//! signed it ([`SignedRoomJoinLinkRequest`], canonical), which a relay carries
//! verbatim. A row of any other version is corrupt.
//!
//! TH-36: a denial leaves a version 5 row in place of the request -- the link
//! it came through and the signed time of the request denied
//! ([`RoomScopedJoinDenial`]) -- so a signed request of that account and link
//! no later than it, relayed again, is refused by its signed time alone. A
//! denial row is no pending request: no listing shows it. It counts toward
//! the quotas. A new row in a full book takes the place of a pending request
//! first (an expired one, else the oldest); only a book that holds no pending
//! request of the room gives up the room's oldest denial: the one this book
//! wrote first. The row keeps that order --
//! the room's denials numbered as this book writes them -- since the signed
//! time is the requester's to choose (LOW-6): a requester denied last could
//! otherwise sign an early time to have its denial go first.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
    room_join_link::SignedRoomJoinLinkRequest,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
/// TH-36: a row holding the request as its requester signed it.
const VALUE_VERSION_SIGNED: u16 = 3;
/// TH-36: a row holding a denial: the signed time denied, the order the book
/// wrote it in, then the link.
const VALUE_VERSION_DENIED: u16 = 5;

/// Per-room cap on pending join requests (ADR 0055 plan slice S25b1): a
/// generous ceiling far above any real Space's realistic approval backlog,
/// kept as a hard bound so a runaway or abusive dialer cannot grow one
/// room's book without limit.
pub const MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM: usize = 256;

/// Per-store cap across every room (ADR 0055 plan slice S25b1), matching the
/// defensive-quota convention [`crate::room_scoped_read_marker::MAX_ROOM_SCOPED_READ_MARKERS`]
/// already follows for this device's other per-room scoped tables.
pub const MAX_ROOM_SCOPED_JOIN_REQUESTS: usize = 4_096;
/// A pending request older than this makes room for a new one in a full book.
const JOIN_REQUEST_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// A pending request signed further ahead than this is treated as stale.
const JOIN_REQUEST_FUTURE_SKEW_MS: u64 = 24 * 60 * 60 * 1000;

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
    /// carries verbatim.
    pub signed: Box<SignedRoomJoinLinkRequest>,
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

/// One row: a pending request, or a denial in its place with the order the
/// book wrote it in.
enum StoredRow {
    Request(RoomScopedJoinRequest),
    Denied(RoomScopedJoinDenial, u64),
}

/// What [`Store::write_join_request`] writes: a request row as it is, or a
/// denial, which takes the room's next denial order.
enum RowValue<'value> {
    Request(&'value [u8]),
    Denial(RoomScopedJoinDenial),
}

/// Outcome of [`Store::put_signed_room_scoped_join_request`]: whether this call
/// created the room/requester pair's first row or refreshed its existing one
/// in place. Either way there is exactly one row per `(room_id,
/// requester_account_id)` afterwards -- never a duplicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedJoinRequestPut {
    Inserted,
    Refreshed,
}

impl Store {
    /// TH-36: stores `request`, as its requester's device signed it (the
    /// caller checked the signatures), in place of any request of the same
    /// requester -- never a second row for the same requester. The two
    /// quotas below are enforced only when this call would add a genuinely
    /// new row: a refresh of an already-stored request never fails on either
    /// bound. A request of another room, or of no request's shape, is
    /// refused, and so is one a held denial covers
    /// ([`RoomScopedJoinRequestError::Denied`]).
    pub fn put_signed_room_scoped_join_request(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
    ) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
        self.put_signed_room_scoped_join_request_since(room_id, request, None)
    }

    /// #35: [`Self::put_signed_room_scoped_join_request`] for a requester
    /// that asks again about the request it first signed at
    /// `pending_since_ms`: a held denial covering that first request refuses
    /// this one too, so asking again never undoes a denial.
    pub fn put_signed_room_scoped_join_request_since(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
        pending_since_ms: Option<u64>,
    ) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
        let value = encode_signed_value(room_id, request)?;
        let requester_account_id = request.statement.requester_account_id;
        let key = encode_key(room_id, requester_account_id);
        let link = Some(request.statement.link_operation_id);
        let incoming = pending_since_ms.map_or(request.statement.requested_at_ms, |since| {
            since.min(request.statement.requested_at_ms)
        });
        self.write_join_request(room_id, &key, RowValue::Request(&value), |stored| {
            !matches!(
                decode_row(requester_account_id, stored),
                Ok(StoredRow::Denied(denial, _)) if denial.covers(link, incoming)
            )
        })?
        .ok_or(RoomScopedJoinRequestError::Denied)
    }

    /// 6e E1 (R-SPACE-3): keeps `request`, relayed by another device holding
    /// the invite permission (TH-36: signed by its requester, which the
    /// caller checked), unless this book holds the same requester's request
    /// as new or newer, or a denial that covers it. Whether the book changed.
    /// The quotas hold as for [`Self::put_signed_room_scoped_join_request`].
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
            self.write_join_request(room_id, &key, RowValue::Request(&value), |stored| {
                match decode_row(requester_account_id, stored) {
                    Ok(StoredRow::Request(stored)) => stored.requested_at_ms < incoming,
                    Ok(StoredRow::Denied(denial, _)) => !denial.covers(link, incoming),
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
    /// removed. In a full book the denial takes the place of a pending request
    /// of the room (an expired one, else the oldest), else of the room's denial
    /// this book wrote first, or is not kept when there is neither.
    pub fn deny_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        link_operation_id: Option<RoomOperationId>,
        denied_through_ms: u64,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let key = encode_key(room_id, requester_account_id);
        let value = RowValue::Denial(RoomScopedJoinDenial {
            link_operation_id,
            denied_through_ms,
        });
        let mut removed_request = false;
        let written = self.write_join_request(room_id, &key, value, |stored| {
            match decode_row(requester_account_id, stored) {
                Ok(StoredRow::Request(stored)) => {
                    removed_request = stored.requested_at_ms <= denied_through_ms;
                    removed_request
                }
                Ok(StoredRow::Denied(held, _)) => {
                    !held.covers(link_operation_id, denied_through_ms)
                }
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
                Some(StoredRow::Denied(denial, _)) => Some(denial),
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
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
        table
            .get(key.as_slice())?
            .map(|value| decode_row(requester_account_id, value.value()))
            .transpose()
    }

    /// Writes `value` under `key`: a new row within the quotas, or in place
    /// of the stored one when `replace` lets it; a denial takes the order
    /// after every denial the room holds. `None` when nothing was written.
    fn write_join_request(
        &self,
        room_id: RoomId,
        key: &[u8; KEY_BYTES],
        value: RowValue<'_>,
        replace: impl FnOnce(&[u8]) -> bool,
    ) -> Result<Option<RoomScopedJoinRequestPut>, RoomScopedJoinRequestError> {
        let write = self.begin_durable_write()?;
        let outcome = {
            let mut table = write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
            let existing = match table.get(key.as_slice())? {
                Some(stored) if !replace(stored.value()) => return Ok(None),
                Some(_) => true,
                None => false,
            };
            let mut per_room: u64 = 0;
            // TH-36: the room's denial this book wrote first, which a new row
            // in a full book replaces -- never one the requester's signed time
            // picks (LOW-6) -- and the last order a denial took.
            let mut first_denial: Option<(u64, Vec<u8>)> = None;
            let mut last_order: u64 = 0;
            // A full book makes room by a pending request first: one that expired, is dated in
            // the future or does not decode, else the oldest pending one (code review
            // store-room-scoped #11), so stale requests never lock a room's book for good.
            // Age expiry and oldest-pending eviction never remove a denial.
            let now_ms = hub_core::time::unix_now_ms_saturating();
            let mut stale: Option<Vec<u8>> = None;
            let mut oldest_pending: Option<(u64, Vec<u8>)> = None;
            if !existing || matches!(value, RowValue::Denial(_)) {
                let (start, end) = room_prefix_range(room_id);
                for entry in table.range(start.as_slice()..=end.as_slice())? {
                    let (stored_key, stored) = entry?;
                    per_room += 1;
                    let row = account_id_from_key(stored_key.value())
                        .and_then(|account| decode_row(account, stored.value()));
                    match row {
                        Ok(StoredRow::Denied(_, order)) => {
                            last_order = last_order.max(order);
                            if first_denial
                                .as_ref()
                                .is_none_or(|(first, _)| order < *first)
                            {
                                first_denial = Some((order, stored_key.value().to_vec()));
                            }
                        }
                        Ok(StoredRow::Request(request)) => {
                            let at = request.requested_at_ms;
                            if at.saturating_add(JOIN_REQUEST_TTL_MS) < now_ms
                                || at > now_ms.saturating_add(JOIN_REQUEST_FUTURE_SKEW_MS)
                            {
                                stale.get_or_insert_with(|| stored_key.value().to_vec());
                            } else if oldest_pending
                                .as_ref()
                                .is_none_or(|(oldest, _)| at < *oldest)
                            {
                                oldest_pending = Some((at, stored_key.value().to_vec()));
                            }
                        }
                        Err(_) => {
                            stale.get_or_insert_with(|| stored_key.value().to_vec());
                        }
                    }
                }
            }
            if !existing {
                let total = table.len()?;
                let room_full = per_room >= MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM as u64;
                let store_full = total >= MAX_ROOM_SCOPED_JOIN_REQUESTS as u64;
                if room_full || store_full {
                    // Pending requests go before any denial: a live denial is evicted only
                    // from a book that holds no pending request of the room.
                    let Some(evicted) = stale
                        .or(oldest_pending.map(|(_, key)| key))
                        .or(first_denial.map(|(_, key)| key))
                    else {
                        return Err(if room_full {
                            RoomScopedJoinRequestError::RoomQuotaExceeded { room_id }
                        } else {
                            RoomScopedJoinRequestError::QuotaExceeded
                        });
                    };
                    table.remove(evicted.as_slice())?;
                }
            }
            let denial_row;
            let row = match value {
                RowValue::Request(row) => row,
                RowValue::Denial(denial) => {
                    let order = last_order
                        .checked_add(1)
                        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
                    denial_row = encode_denial(denial, order);
                    denial_row.as_slice()
                }
            };
            table.insert(key.as_slice(), row)?;
            if existing {
                RoomScopedJoinRequestPut::Refreshed
            } else {
                RoomScopedJoinRequestPut::Inserted
            }
        };
        self.commit_durable(write)?;
        Ok(Some(outcome))
    }

    /// Every pending request in `room_id`, oldest first, then by requester
    /// account id -- a deterministic order for a caller (the owner's
    /// approval queue) that has no other natural ordering to fall back on.
    pub fn room_scoped_join_requests(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedJoinRequest>, RoomScopedJoinRequestError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
        let (start, end) = room_prefix_range(room_id);
        let mut requests = Vec::new();
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            // A row that does not decode is left out of the listing (and goes first when the
            // book is full): it never hides the room's other requests.
            if let Ok(StoredRow::Request(request)) = account_id_from_key(key.value())
                .and_then(|requester| decode_row(requester, value.value()))
            {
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
        let write = self.begin_durable_write()?;
        let removed = {
            let mut table = write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
            table.remove(key.as_slice())?.is_some_and(|stored| {
                !matches!(
                    decode_row(requester_account_id, stored.value()),
                    Ok(StoredRow::Denied(..))
                )
            })
        };
        self.commit_durable(write)?;
        Ok(removed)
    }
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

/// A version 5 row: its version, the denial's time, the order the book wrote
/// it in, a presence byte and the link when present.
fn encode_denial(denial: RoomScopedJoinDenial, order: u64) -> Vec<u8> {
    let mut value = Vec::with_capacity(2 + 8 + 8 + 1 + RoomOperationId::BYTE_LEN);
    value.extend_from_slice(&VALUE_VERSION_DENIED.to_be_bytes());
    value.extend_from_slice(&denial.denied_through_ms.to_be_bytes());
    value.extend_from_slice(&order.to_be_bytes());
    match denial.link_operation_id {
        Some(link) => {
            value.push(1);
            value.extend_from_slice(link.as_bytes());
        }
        None => value.push(0),
    }
    value
}

/// A version 5 row's denial and the order the book wrote it in, after its
/// version.
fn decode_denial(body: &[u8]) -> Result<(RoomScopedJoinDenial, u64), RoomScopedJoinRequestError> {
    let (through, rest) = body
        .split_first_chunk::<8>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    let (order, rest) = rest
        .split_first_chunk::<8>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    let (link_operation_id, rest) = decode_link(rest)?;
    if !rest.is_empty() {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    Ok((
        RoomScopedJoinDenial {
            link_operation_id,
            denied_through_ms: u64::from_be_bytes(*through),
        },
        u64::from_be_bytes(*order),
    ))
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
        return decode_denial(body).map(|(denial, order)| StoredRow::Denied(denial, order));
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
        signed: Box::new(signed),
    })
}

/// A request row: version 3, the request as its requester signed it.
fn decode_value(
    requester_account_id: AccountId,
    value: &[u8],
) -> Result<RoomScopedJoinRequest, RoomScopedJoinRequestError> {
    let (version, body) = value
        .split_first_chunk::<2>()
        .ok_or(RoomScopedJoinRequestError::Corrupt)?;
    if u16::from_be_bytes(*version) != VALUE_VERSION_SIGNED {
        return Err(RoomScopedJoinRequestError::Corrupt);
    }
    decode_signed_value(requester_account_id, body)
}

/// A denial row's link: its presence byte, then the link's id when present,
/// and the bytes after it.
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

store_error_from_redb!(RoomScopedJoinRequestError);

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> (RoomId, AccountId) {
        (RoomId::from_bytes([1; 32]), AccountId::from_bytes([2; 32]))
    }

    /// The `index`th of many distinct, nonzero requester accounts.
    fn nth_account(index: usize) -> AccountId {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        AccountId::from_bytes(bytes)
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
        let request = signed(room_id, account_id, 1_000, "Ada");
        let outcome = store
            .put_signed_room_scoped_join_request(room_id, &request)
            .unwrap();
        assert_eq!(outcome, RoomScopedJoinRequestPut::Inserted);

        let expected = RoomScopedJoinRequest {
            requester_account_id: account_id,
            requested_at_ms: 1_000,
            link_operation_id: Some(RoomOperationId::from_bytes([7; 32])),
            display_name: Some("Ada".to_owned()),
            note: None,
            signed: Box::new(request),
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
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, 1_000, "Ada"),
            )
            .unwrap();
        let outcome = store
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, 2_000, "Ada Lovelace"),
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

        for (account_id, requested_at_ms) in
            [(late, 2_000), (early_high, 1_000), (early_low, 1_000)]
        {
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(room_id, account_id, requested_at_ms, "Ada"),
                )
                .unwrap();
        }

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
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, 1_000, "Ada"),
            )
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
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, 1_000, "Ada"),
            )
            .unwrap();
        assert_eq!(
            store.room_scoped_join_requests(other_room_id).unwrap(),
            Vec::new()
        );
    }

    /// A full room makes room for a new request by its oldest pending one, never by a
    /// refresh, so stale or flooded books never lock a room for good (store-room-scoped #11).
    #[test]
    fn per_room_quota_evicts_the_oldest_pending_request_and_does_not_block_a_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([4; 32]);
        let base = hub_core::time::unix_now_ms_saturating() - 60 * 60 * 1000;

        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(room_id, nth_account(index), base + index as u64, "Ada"),
                )
                .unwrap();
        }

        // Refreshing an already-stored row never trips the per-room bound.
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(room_id, nth_account(0), base + 10_000, "Ada"),
                )
                .unwrap(),
            RoomScopedJoinRequestPut::Refreshed
        );

        // A new row past the bound takes the place of the oldest pending one.
        let overflow = signed(room_id, AccountId::from_bytes([0xAA; 32]), base, "Ada");
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(room_id, &overflow)
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        let requests = store.room_scoped_join_requests(room_id).unwrap();
        assert_eq!(requests.len(), MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM);
        assert!(
            requests
                .iter()
                .all(|request| request.requester_account_id != nth_account(1))
        );
        assert!(
            requests
                .iter()
                .any(|request| request.requester_account_id == nth_account(0))
        );
    }

    /// A full room gives up a pending request, never a denial, while it holds one.
    #[test]
    fn a_full_room_keeps_its_denials_while_a_pending_request_can_go() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([6; 32]);
        let now = hub_core::time::unix_now_ms_saturating();
        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(
                        room_id,
                        nth_account(index),
                        now - 10_000 + index as u64,
                        "Ada",
                    ),
                )
                .unwrap();
        }
        store
            .deny_room_scoped_join_request(room_id, nth_account(0), None, now)
            .unwrap();
        store
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, AccountId::from_bytes([0xAC; 32]), now - 100, "Ada"),
            )
            .unwrap();
        assert!(
            store
                .room_scoped_join_denial(room_id, nth_account(0))
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .room_scoped_join_requests(room_id)
                .unwrap()
                .iter()
                .all(|request| request.requester_account_id != nth_account(1))
        );
    }

    /// An expired request goes before any fresher one.
    #[test]
    fn a_full_room_evicts_an_expired_request_first() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([5; 32]);
        let now = hub_core::time::unix_now_ms_saturating();
        let expired_at = now - JOIN_REQUEST_TTL_MS - 1;
        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            let at = if index == 7 { expired_at } else { now - 1_000 };
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(room_id, nth_account(index), at, "Ada"),
                )
                .unwrap();
        }
        store
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, AccountId::from_bytes([0xAB; 32]), now - 500, "Ada"),
            )
            .unwrap();
        let requests = store.room_scoped_join_requests(room_id).unwrap();
        assert!(
            requests
                .iter()
                .all(|request| request.requester_account_id != nth_account(7))
        );
        assert_eq!(requests.len(), MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM);
    }

    /// Only a signed request row and a denial row read: a row of another
    /// version, the unsigned rows of builds before TH-36 among them, is
    /// corrupt, and so is a signed row of another requester.
    #[test]
    fn a_row_of_another_version_or_requester_is_corrupt() {
        let (room_id, account_id) = scope();
        let request = signed(room_id, account_id, 1_000, "Ada");
        let row = encode_signed_value(room_id, &request).unwrap();
        assert!(matches!(
            decode_row(account_id, &row),
            Ok(StoredRow::Request(stored)) if *stored.signed == request
        ));
        assert!(matches!(
            decode_row(AccountId::from_bytes([3; 32]), &row),
            Err(RoomScopedJoinRequestError::Corrupt)
        ));
        let mut unsigned = vec![0, 2];
        unsigned.extend_from_slice(&1_000_u64.to_be_bytes());
        unsigned.push(3);
        unsigned.extend_from_slice(b"Ada");
        unsigned.push(0);
        for version in [0_u8, 1, 2, 4, 6] {
            unsigned[1] = version;
            assert!(matches!(
                decode_row(account_id, &unsigned),
                Err(RoomScopedJoinRequestError::Corrupt)
            ));
        }
        let mut other = row;
        other[1] = 2;
        assert!(matches!(
            decode_row(account_id, &other),
            Err(RoomScopedJoinRequestError::Corrupt)
        ));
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
                DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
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
            device_authorization: GovernanceEnvelope {
                signer: hub_core::governance::GovernanceSigner::Root,
                unsigned: GovernanceUnsigned {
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
                signature: Ed25519Signature::from_bytes([16; 64]),
            },
            ext: Default::default(),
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
        assert_eq!(*stored.signed, request);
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
                .map(|stored| stored.signed),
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

    /// #35: a requester asking again about its first request, signed at
    /// 2,000 and denied, is refused however late it signs the new one;
    /// without the first time, a later request is taken (LOW-6).
    #[test]
    fn asking_again_about_a_denied_request_stays_denied() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        let first = signed(room_id, account_id, 2_000, "Ada");
        store
            .put_signed_room_scoped_join_request(room_id, &first)
            .unwrap();
        store
            .deny_room_scoped_join_request(room_id, account_id, link, 2_000)
            .unwrap();
        let again = signed(room_id, account_id, 9_000, "Ada");
        assert!(matches!(
            store.put_signed_room_scoped_join_request_since(room_id, &again, Some(2_000)),
            Err(RoomScopedJoinRequestError::Denied)
        ));
        assert!(store.room_scoped_join_requests(room_id).unwrap().is_empty());
        assert!(
            store
                .put_signed_room_scoped_join_request_since(room_id, &again, None)
                .is_ok()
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
        let newcomer = signed(other_room, AccountId::from_bytes([0xee; 32]), 5_000, "New");
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(other_room, &newcomer)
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

    /// TH-36 (LOW-6): a full book gives the place of the denial it wrote first, whatever time
    /// the requester signed its request at. A requester whose request was denied last cannot
    /// have its denial go first by signing an early time, and so reappear once sybil requests
    /// fill the book.
    #[test]
    fn a_full_book_drops_the_denial_it_wrote_first_not_the_earliest_signed() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, _) = scope();
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        for index in 0..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM - 1 {
            store
                .deny_room_scoped_join_request(room_id, nth_account(index), link, 10_000)
                .unwrap();
        }
        let early = AccountId::from_bytes([0xaa; 32]);
        let denied = signed(room_id, early, 1, "Early");
        store
            .merge_room_scoped_join_request(room_id, &denied)
            .unwrap();
        assert!(
            store
                .deny_room_scoped_join_request(room_id, early, link, 1)
                .unwrap()
        );

        let newcomer = signed(room_id, AccountId::from_bytes([0xee; 32]), 20_000, "New");
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(room_id, &newcomer)
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        assert_eq!(
            store
                .room_scoped_join_denial(room_id, nth_account(0))
                .unwrap(),
            None,
            "the denial written first gave way"
        );
        assert!(
            store
                .room_scoped_join_denial(room_id, early)
                .unwrap()
                .is_some(),
            "the denial written last stands"
        );
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &denied)
                .unwrap(),
            "the denied request relayed again stays denied"
        );
    }
}
