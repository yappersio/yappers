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
//! TH-36: a request row, version 1, is the request as its requester's device
//! signed it ([`SignedRoomJoinLinkRequest`], canonical), which a relay carries
//! verbatim. A row of any other version is corrupt.
//!
//! TH-36: a denial is a row of its own (`ROOM_SCOPED_JOIN_DENIALS`), keyed by room,
//! requester and the link it came through, with the signed time of the request
//! denied ([`RoomScopedJoinDenial`]): a signed request of that account and link no
//! later than it, relayed again, is refused by its signed time alone, and a
//! request through another link is kept beside it without lifting it. A denial
//! is no pending request: no listing shows it. Denials and pending requests share
//! the quotas. A new row in a full book takes the place of a stale pending
//! request (expired, dated in the future, or unreadable), else of the newest
//! pending request of the link holding the most pending requests. The removed
//! row is local bookkeeping only: no denial or signed decision is written, so
//! that requester may ask again later, and a link's only request is never
//! dropped. Only a book with nothing to give up refuses and counts the refusal
//! for whoever decides ([`RoomScopedJoinRefusals`]). A
//! new denial may take the place of the room's oldest denial, and a new request
//! only in a book that holds no current pending request of the room: the one
//! this book wrote first. The book keeps that order -- the room's denials
//! numbered as this book writes them -- since the signed time is the
//! requester's to choose (LOW-6): a requester denied last could otherwise sign
//! an early time to have its denial go first. A denial expires a request lifetime
//! (`JOIN_REQUEST_TTL_MS`) after the signed time it covers: every request it covers is stale by
//! then, so it refuses nothing more, reads as none, and a full book gives its place first.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
    room_join_link::SignedRoomJoinLinkRequest,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
/// TH-36: a row holding the request as its requester signed it.
const VALUE_VERSION_SIGNED: u16 = 1;
/// A denial's key: room(32) ++ requester(32) ++ link(32, zero for none).
const DENIAL_KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN + RoomOperationId::BYTE_LEN;

/// Per-room cap on pending join requests (ADR 0055 plan slice S25b1): a
/// generous ceiling far above any real Space's realistic approval backlog,
/// kept as a hard bound so a runaway or abusive dialer cannot grow one
/// room's book without limit.
///
/// bound: stranger -- join requests from strangers; expire after 30 days.
pub const MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM: usize = 256;

/// Per-store cap across every room (ADR 0055 plan slice S25b1): requests come from
/// other people, so a runaway or abusive dialer cannot grow the book without limit.
///
/// bound: stranger -- join requests from strangers; expire after 30 days.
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
    /// Whether this denial still guards anything at `now_ms`: it covers requests signed up to
    /// its time, and a request older than `JOIN_REQUEST_TTL_MS` is stale anyway, so past that
    /// the denial expires and the requester may ask again.
    #[must_use]
    pub fn expired(&self, now_ms: u64) -> bool {
        self.denied_through_ms.saturating_add(JOIN_REQUEST_TTL_MS) < now_ms
    }

    /// Whether a request through `link_operation_id`, signed at
    /// `requested_at_ms`, is one this denial covers.
    #[must_use]
    pub fn covers(&self, link_operation_id: Option<RoomOperationId>, requested_at_ms: u64) -> bool {
        self.link_operation_id == link_operation_id && requested_at_ms <= self.denied_through_ms
    }
}

/// US-08: the new requests a room's full book refused on this device, and when it last did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomScopedJoinRefusals {
    pub count: u64,
    pub last_refused_at_ms: u64,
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
    /// caller checked the signatures), in place of any pending request of
    /// the same requester -- never a second row for the same requester. The
    /// quotas are enforced only when this call would add a genuinely new
    /// row: a refresh of an already-stored request never fails on either
    /// bound. A request of another room, or of no request's shape, is
    /// refused, and so is one a held denial of its link covers
    /// ([`RoomScopedJoinRequestError::Denied`]); a denial of another link
    /// stays as it is.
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
        let requester = request.statement.requester_account_id;
        let link = Some(request.statement.link_operation_id);
        let incoming = pending_since_ms.map_or(request.statement.requested_at_ms, |since| {
            since.min(request.statement.requested_at_ms)
        });
        let write = self.begin_durable_write()?;
        if denial_in(&write, room_id, requester, link)?
            .is_some_and(|denial| denial.covers(link, incoming))
        {
            return Err(RoomScopedJoinRequestError::Denied);
        }
        let outcome = match put_request_in(&write, room_id, requester, &value) {
            Err(
                full @ (RoomScopedJoinRequestError::RoomQuotaExceeded { .. }
                | RoomScopedJoinRequestError::QuotaExceeded),
            ) => {
                // US-08: the requester is told to retry later; whoever decides sees the count.
                note_refusal_in(&write, room_id)?;
                self.commit_durable(write)?;
                return Err(full);
            }
            outcome => outcome?,
        };
        self.commit_durable(write)?;
        Ok(outcome)
    }

    /// US-08: the new requests `room_id`'s full book refused on this device.
    pub fn room_scoped_join_refusals(
        &self,
        room_id: RoomId,
    ) -> Result<RoomScopedJoinRefusals, RoomScopedJoinRequestError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_JOIN_REFUSALS)?;
        Ok(table
            .get(room_id.as_bytes().as_slice())?
            .map_or_else(RoomScopedJoinRefusals::default, |value| {
                decode_refusals(value.value())
            }))
    }

    /// 6e E1 (R-SPACE-3): keeps `request`, relayed by another device holding
    /// the invite permission (TH-36: signed by its requester, which the
    /// caller checked), unless this book holds the same requester's request
    /// as new or newer, or a denial of its link that covers it. Whether the
    /// book changed. The quotas hold as for
    /// [`Self::put_signed_room_scoped_join_request`].
    pub fn merge_room_scoped_join_request(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let value = encode_signed_value(room_id, request)?;
        let requester = request.statement.requester_account_id;
        let incoming = request.statement.requested_at_ms;
        let link = Some(request.statement.link_operation_id);
        let write = self.begin_durable_write()?;
        let held = pending_in(&write, room_id, requester)?;
        if held.is_some_and(|held| held.requested_at_ms >= incoming)
            || denial_in(&write, room_id, requester, link)?
                .is_some_and(|denial| denial.covers(link, incoming))
        {
            return Ok(false);
        }
        put_request_in(&write, room_id, requester, &value)?;
        self.commit_durable(write)?;
        Ok(true)
    }

    /// TH-36: denies `room_id`'s request from `requester_account_id` through
    /// `link_operation_id`, signed at `denied_through_ms`: a pending request
    /// of that requester through that link no later than it gives way to
    /// the denial, which the book then holds so the same request, relayed
    /// again, is refused. A newer pending request stands, and a held denial
    /// of the same link covering as much stands as it is. Whether a pending
    /// request was removed. In a full book the denial takes the place of a
    /// pending request of the room (an expired one, else the oldest), else
    /// of the room's denial this book wrote first.
    pub fn deny_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        link_operation_id: Option<RoomOperationId>,
        denied_through_ms: u64,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let write = self.begin_durable_write()?;
        let removed = {
            let held = write
                .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
                .get(encode_key(room_id, requester_account_id).as_slice())?
                .map(|stored| decode_value(requester_account_id, stored.value()).ok());
            // A row that does not decode gives way like a covered request.
            let gives_way = held.is_some_and(|held| {
                held.is_none_or(|held| {
                    held.link_operation_id == link_operation_id
                        && held.requested_at_ms <= denied_through_ms
                })
            });
            if gives_way {
                write
                    .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
                    .remove(encode_key(room_id, requester_account_id).as_slice())?;
            }
            gives_way
        };
        let held = denial_in(&write, room_id, requester_account_id, link_operation_id)?;
        if held.is_none_or(|held| !held.covers(link_operation_id, denied_through_ms)) {
            let key = denial_key(room_id, requester_account_id, link_operation_id);
            let room = room_usage(&write, room_id)?;
            if held.is_none() && !make_room(&write, room_id, &room, Freed::Denial)? {
                // A full book that holds nothing to give up keeps no new denial.
                self.commit_durable(write)?;
                return Ok(removed);
            }
            write.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?.insert(
                key.as_slice(),
                encode_denial(denied_through_ms, room.last_denial_order + 1).as_slice(),
            )?;
        }
        self.commit_durable(write)?;
        Ok(removed)
    }

    /// TH-36: the denial `room_id`'s book holds for `requester_account_id`, if
    /// any: the one this book wrote last when it holds denials of several
    /// links ([`Self::room_scoped_join_denial_of_link`] reads one link's).
    pub fn room_scoped_join_denial(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<Option<RoomScopedJoinDenial>, RoomScopedJoinRequestError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?;
        let (start, end) = requester_denial_range(room_id, requester_account_id);
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let mut latest: Option<(u64, RoomScopedJoinDenial)> = None;
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            if let Ok((denial, order)) = decode_denial(key.value(), value.value())
                && !denial.expired(now_ms)
                && latest.is_none_or(|(latest, _)| order > latest)
            {
                latest = Some((order, denial));
            }
        }
        Ok(latest.map(|(_, denial)| denial))
    }

    /// TH-36: the denial `room_id`'s book holds for `requester_account_id`'s
    /// requests through `link_operation_id`, if any.
    pub fn room_scoped_join_denial_of_link(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        link_operation_id: Option<RoomOperationId>,
    ) -> Result<Option<RoomScopedJoinDenial>, RoomScopedJoinRequestError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?;
        let key = denial_key(room_id, requester_account_id, link_operation_id);
        let now_ms = hub_core::time::unix_now_ms_saturating();
        Ok(table
            .get(key.as_slice())?
            .and_then(|value| decode_denial(&key, value.value()).ok())
            .map(|(denial, _)| denial)
            .filter(|denial| !denial.expired(now_ms)))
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
            if let Ok(request) = account_id_from_key(key.value())
                .and_then(|requester| decode_value(requester, value.value()))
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
        let read = self.database().begin_read()?;
        read.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
            .get(encode_key(room_id, requester_account_id).as_slice())?
            .map(|value| decode_value(requester_account_id, value.value()))
            .transpose()
    }

    /// Removes `room_id`'s rows for `requester_account_id`: its pending
    /// request, once approved or resolved, and the denials the requester's
    /// membership makes moot. Whether a pending request was removed --
    /// `false` (never an error) when there was none, so approving an
    /// already-resolved request is idempotent from this table's own point of
    /// view.
    pub fn remove_room_scoped_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<bool, RoomScopedJoinRequestError> {
        let write = self.begin_durable_write()?;
        let removed = write
            .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
            .remove(encode_key(room_id, requester_account_id).as_slice())?
            .is_some();
        let (start, end) = requester_denial_range(room_id, requester_account_id);
        write
            .open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?
            .retain_in(start.as_slice()..=end.as_slice(), |_, _| false)?;
        self.commit_durable(write)?;
        Ok(removed)
    }
}

/// `requester`'s pending request in `room_id` as `write` holds it; a row that does not decode
/// reads as none.
fn pending_in(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    requester: AccountId,
) -> Result<Option<RoomScopedJoinRequest>, RoomScopedJoinRequestError> {
    Ok(write
        .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
        .get(encode_key(room_id, requester).as_slice())?
        .and_then(|value| decode_value(requester, value.value()).ok()))
}

/// The denial `room_id`'s book holds for `requester`'s requests through `link`.
fn denial_in(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    requester: AccountId,
    link: Option<RoomOperationId>,
) -> Result<Option<RoomScopedJoinDenial>, RoomScopedJoinRequestError> {
    let key = denial_key(room_id, requester, link);
    let now_ms = hub_core::time::unix_now_ms_saturating();
    Ok(write
        .open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?
        .get(key.as_slice())?
        .and_then(|value| decode_denial(&key, value.value()).ok())
        .map(|(denial, _)| denial)
        .filter(|denial| !denial.expired(now_ms)))
}

/// Writes `requester`'s pending request row, in place of the one held or as a new row within
/// the quotas.
fn put_request_in(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    requester: AccountId,
    value: &[u8],
) -> Result<RoomScopedJoinRequestPut, RoomScopedJoinRequestError> {
    let key = encode_key(room_id, requester);
    let existing = write
        .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
        .get(key.as_slice())?
        .is_some();
    if !existing {
        let room = room_usage(write, room_id)?;
        if !make_room(write, room_id, &room, Freed::Request)? {
            return Err(
                if room.rows >= MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM as u64 {
                    RoomScopedJoinRequestError::RoomQuotaExceeded { room_id }
                } else {
                    RoomScopedJoinRequestError::QuotaExceeded
                },
            );
        }
    }
    write
        .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
        .insert(key.as_slice(), value)?;
    Ok(if existing {
        RoomScopedJoinRequestPut::Refreshed
    } else {
        RoomScopedJoinRequestPut::Inserted
    })
}

/// What one room's book holds: its pending requests and denials together (they share the
/// quotas), and what a full book gives up first.
struct RoomUsage {
    rows: u64,
    /// A pending request that expired, is dated in the future or does not decode.
    stale: Option<Vec<u8>>,
    /// Whether the room holds a current (not stale) pending request.
    holds_pending: bool,
    /// A denial that expired ([`RoomScopedJoinDenial::expired`]) or does not decode: it guards
    /// nothing, so a full book gives its place first.
    stale_denial: Option<Vec<u8>>,
    /// The room's denial this book wrote first: never one the requester's signed time picks
    /// (LOW-6).
    first_denial: Option<(u64, Vec<u8>)>,
    last_denial_order: u64,
}

fn room_usage(
    write: &redb::WriteTransaction,
    room_id: RoomId,
) -> Result<RoomUsage, RoomScopedJoinRequestError> {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let mut usage = RoomUsage {
        rows: 0,
        stale: None,
        holds_pending: false,
        stale_denial: None,
        first_denial: None,
        last_denial_order: 0,
    };
    let (start, end) = room_prefix_range(room_id);
    let requests = write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    for entry in requests.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        usage.rows += 1;
        match account_id_from_key(key.value())
            .and_then(|account| decode_value(account, value.value()))
        {
            Ok(request) => {
                let at = request.requested_at_ms;
                if at.saturating_add(JOIN_REQUEST_TTL_MS) < now_ms
                    || at > now_ms.saturating_add(JOIN_REQUEST_FUTURE_SKEW_MS)
                {
                    usage.stale.get_or_insert_with(|| key.value().to_vec());
                } else {
                    usage.holds_pending = true;
                }
            }
            Err(_) => {
                usage.stale.get_or_insert_with(|| key.value().to_vec());
            }
        }
    }
    let (start, end) = room_denial_range(room_id);
    let denials = write.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?;
    for entry in denials.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        usage.rows += 1;
        let decoded = decode_denial(key.value(), value.value()).ok();
        if decoded.is_none_or(|(denial, _)| denial.expired(now_ms)) {
            usage
                .stale_denial
                .get_or_insert_with(|| key.value().to_vec());
        }
        let order = decoded.map_or(0, |(_, order)| order);
        usage.last_denial_order = usage.last_denial_order.max(order);
        if usage
            .first_denial
            .as_ref()
            .is_none_or(|(first, _)| order < *first)
        {
            usage.first_denial = Some((order, key.value().to_vec()));
        }
    }
    Ok(usage)
}

/// The kind of row [`make_room`] frees a place for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Freed {
    Request,
    Denial,
}

/// Removes the newest pending request of the link holding the most pending requests, never a
/// link's only request. This is a local bookkeeping drop only: no denial or signed decision is
/// written, so the requester may ask again later.
fn evict_from_hot_source(
    write: &redb::WriteTransaction,
    room_id: RoomId,
) -> Result<bool, RoomScopedJoinRequestError> {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let (start, end) = room_prefix_range(room_id);
    let mut requests = write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    let mut entries = Vec::<([u8; 32], u64, Vec<u8>)>::new();
    for entry in requests.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let Some(account) = account_id_from_key(key.value()).ok() else {
            continue;
        };
        let Ok(request) = decode_value(account, value.value()) else {
            continue;
        };
        let at = request.requested_at_ms;
        if at.saturating_add(JOIN_REQUEST_TTL_MS) < now_ms
            || at > now_ms.saturating_add(JOIN_REQUEST_FUTURE_SKEW_MS)
        {
            continue;
        }
        let source = request
            .link_operation_id
            .map_or([0_u8; 32], |link| *link.as_bytes());
        entries.push((source, at, key.value().to_vec()));
    }
    // The shared request-window rule (the mailbox pools and the friend window use it too):
    // the link holding the most pending requests loses its newest one, equal times falling to
    // the smaller key. A link's only request is never dropped.
    let victim = hub_core::request_fairness::flood_victim(
        &entries,
        |entry| (entry.0, (entry.1, std::cmp::Reverse(entry.2.clone()))),
        |_| Ok::<_, RoomScopedJoinRequestError>(hub_core::request_fairness::Custody::Local),
    )?;
    let Some((_, _, key)) = victim.and_then(|index| entries.get(index)) else {
        return Ok(false);
    };
    requests.remove(key.as_slice())?;
    Ok(true)
}

/// Frees one row for a new one when the room's book or the store is full: a stale pending
/// request, else an expired denial, else for a new request the newest request of the hottest link (so a stranger fleet
/// cannot refuse every later peer and a real request is not silently replaced), else the
/// room's first denial -- for a new request only in a book with no current pending request
/// (LOW-6). `false` when the book is full and holds nothing to give up: the caller refuses the
/// new row.
fn make_room(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    room: &RoomUsage,
    freed: Freed,
) -> Result<bool, RoomScopedJoinRequestError> {
    let total = write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?.len()?
        + write.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?.len()?;
    if room.rows < MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM as u64
        && total < MAX_ROOM_SCOPED_JOIN_REQUESTS as u64
    {
        return Ok(true);
    }
    if let Some(key) = room.stale.as_ref() {
        write
            .open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?
            .remove(key.as_slice())?;
        return Ok(true);
    }
    if let Some(key) = room.stale_denial.as_ref() {
        write
            .open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?
            .remove(key.as_slice())?;
        return Ok(true);
    }
    if freed == Freed::Request && evict_from_hot_source(write, room_id)? {
        return Ok(true);
    }
    if let Some((_, key)) = room.first_denial.as_ref()
        && (freed == Freed::Denial || !room.holds_pending)
    {
        write
            .open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?
            .remove(key.as_slice())?;
        return Ok(true);
    }
    Ok(false)
}

/// US-08: counts one refused request in `room_id`'s refusal row.
fn note_refusal_in(
    write: &redb::WriteTransaction,
    room_id: RoomId,
) -> Result<(), RoomScopedJoinRequestError> {
    let mut table = write.open_table(schema::ROOM_SCOPED_JOIN_REFUSALS)?;
    let held = table
        .get(room_id.as_bytes().as_slice())?
        .map_or_else(RoomScopedJoinRefusals::default, |value| {
            decode_refusals(value.value())
        });
    let mut value = [0_u8; 16];
    value[..8].copy_from_slice(&held.count.saturating_add(1).to_be_bytes());
    value[8..].copy_from_slice(&hub_core::time::unix_now_ms_saturating().to_be_bytes());
    table.insert(room_id.as_bytes().as_slice(), value.as_slice())?;
    Ok(())
}

/// A refusal row: the count, then the time of the last refusal. A row of another shape reads as
/// none.
fn decode_refusals(value: &[u8]) -> RoomScopedJoinRefusals {
    let Ok(value) = <&[u8; 16]>::try_from(value) else {
        return RoomScopedJoinRefusals::default();
    };
    RoomScopedJoinRefusals {
        count: u64::from_be_bytes(value[..8].try_into().expect("fixed count")),
        last_refused_at_ms: u64::from_be_bytes(value[8..].try_into().expect("fixed time")),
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

/// A denial's key: the room, the requester, then the link (all zero for none: no link id is
/// zero).
fn denial_key(
    room_id: RoomId,
    requester: AccountId,
    link: Option<RoomOperationId>,
) -> [u8; DENIAL_KEY_BYTES] {
    let mut key = [0_u8; DENIAL_KEY_BYTES];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..64].copy_from_slice(requester.as_bytes());
    if let Some(link) = link {
        key[64..].copy_from_slice(link.as_bytes());
    }
    key
}

fn requester_denial_range(
    room_id: RoomId,
    requester: AccountId,
) -> ([u8; DENIAL_KEY_BYTES], [u8; DENIAL_KEY_BYTES]) {
    let start = denial_key(room_id, requester, None);
    let mut end = start;
    end[64..].fill(0xff);
    (start, end)
}

fn room_denial_range(room_id: RoomId) -> ([u8; DENIAL_KEY_BYTES], [u8; DENIAL_KEY_BYTES]) {
    let mut start = [0_u8; DENIAL_KEY_BYTES];
    start[..32].copy_from_slice(room_id.as_bytes());
    let mut end = [0xff_u8; DENIAL_KEY_BYTES];
    end[..32].copy_from_slice(room_id.as_bytes());
    (start, end)
}

/// A denial row: the signed time denied, then the order the book wrote it in.
fn encode_denial(denied_through_ms: u64, order: u64) -> [u8; 16] {
    let mut value = [0_u8; 16];
    value[..8].copy_from_slice(&denied_through_ms.to_be_bytes());
    value[8..].copy_from_slice(&order.to_be_bytes());
    value
}

/// A denial row's denial (its link from the key) and the order the book wrote it in.
fn decode_denial(
    key: &[u8],
    value: &[u8],
) -> Result<(RoomScopedJoinDenial, u64), RoomScopedJoinRequestError> {
    let (key, value): (&[u8; DENIAL_KEY_BYTES], &[u8; 16]) = (
        key.try_into()
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?,
        value
            .try_into()
            .map_err(|_| RoomScopedJoinRequestError::Corrupt)?,
    );
    let link: [u8; 32] = key[64..].try_into().expect("fixed link bytes");
    Ok((
        RoomScopedJoinDenial {
            link_operation_id: (link != [0; 32]).then(|| RoomOperationId::from_bytes(link)),
            denied_through_ms: u64::from_be_bytes(value[..8].try_into().expect("fixed time")),
        },
        u64::from_be_bytes(value[8..].try_into().expect("fixed order")),
    ))
}

/// A version 1 row: its version, then `request` in its canonical form.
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

/// A version 1 row's request, which must be `requester_account_id`'s.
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

/// A request row: version 1, the request as its requester signed it.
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

    /// `offset_ms` after a fixed time an hour before the test started: a recent signed time, so a
    /// denial of it is still held (denials expire a request lifetime after what they cover).
    fn t(offset_ms: u64) -> u64 {
        static BASE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        *BASE.get_or_init(|| hub_core::time::unix_now_ms_saturating() - 60 * 60 * 1_000) + offset_ms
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

    /// A flood from two links cannot evict a real request through a third link, and never
    /// writes a denial. The earliest real request stays; a later real request is admitted.
    #[test]
    fn a_join_flood_never_evicts_a_real_request_or_writes_a_denial() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([4; 32]);
        let base = hub_core::time::unix_now_ms_saturating() - 60 * 60 * 1000;
        let real = AccountId::from_bytes([0xAA; 32]);
        let real_link = [0x71; 32];

        // The earliest real request arrives first.
        store
            .put_signed_room_scoped_join_request(
                room_id,
                &signed_via(room_id, real, base, "Real", real_link),
            )
            .unwrap();

        // One thousand stranger attempts from two links churn the hot groups only.
        for index in 0..1_000_usize {
            let link = if index % 2 == 0 {
                [0x72; 32]
            } else {
                [0x73; 32]
            };
            let request = signed_via(
                room_id,
                nth_account(index),
                base + index as u64 + 1,
                "Flood",
                link,
            );
            let _ = store.put_signed_room_scoped_join_request(room_id, &request);
        }
        assert_eq!(
            store.room_scoped_join_refusals(room_id).unwrap(),
            RoomScopedJoinRefusals::default(),
            "replacement never counts a refusal"
        );

        let held = store.room_scoped_join_requests(room_id).unwrap();
        assert!(
            held.iter().any(|request| {
                request.requester_account_id == real && request.requested_at_ms == base
            }),
            "the earliest real request stays"
        );
        assert_eq!(held.len(), MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM);

        let later_real = AccountId::from_bytes([0xAB; 32]);
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed_via(room_id, later_real, base + 20_000, "Real", real_link),
                )
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        let held = store.room_scoped_join_requests(room_id).unwrap();
        assert!(held.iter().any(|request| {
            request.requester_account_id == real && request.requested_at_ms == base
        }));
        assert!(
            held.iter()
                .any(|request| request.requester_account_id == later_real)
        );

        // The flood keeps coming after both real requests: it only churns its own links.
        for index in 1_000..1_300_usize {
            let link = if index % 2 == 0 {
                [0x72; 32]
            } else {
                [0x73; 32]
            };
            let request = signed_via(
                room_id,
                nth_account(index),
                base + 30_000 + index as u64,
                "Flood",
                link,
            );
            let _ = store.put_signed_room_scoped_join_request(room_id, &request);
        }
        let held = store.room_scoped_join_requests(room_id).unwrap();
        assert!(
            held.iter()
                .any(|request| request.requester_account_id == real),
            "the earliest real request survives the flood"
        );
        assert!(
            held.iter()
                .any(|request| request.requester_account_id == later_real),
            "the later real request survives the flood"
        );
        assert_eq!(
            store.room_scoped_join_denial(room_id, real).unwrap(),
            None,
            "a flood drop writes no denial"
        );
        assert_eq!(
            store
                .room_scoped_join_denial(room_id, nth_account(999))
                .unwrap(),
            None,
            "a flood drop writes no denial for the dropped requester either"
        );
        assert_eq!(
            store.room_scoped_join_refusals(room_id).unwrap(),
            RoomScopedJoinRefusals::default()
        );
    }

    /// A denial holds per link: a request through another link is kept beside it, and a request
    /// through the denied link stays refused after it (no bypass through a second link).
    #[test]
    fn a_denial_of_one_link_stays_beside_a_request_through_another() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let link_a = Some(RoomOperationId::from_bytes([7; 32]));
        let link_b = Some(RoomOperationId::from_bytes([8; 32]));
        store
            .put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, t(1_000), "Ada"),
            )
            .unwrap();
        assert!(
            store
                .deny_room_scoped_join_request(room_id, account_id, link_a, t(1_000))
                .unwrap()
        );
        let via_b = signed_via(room_id, account_id, t(2_000), "Ada", [8; 32]);
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(room_id, &via_b)
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        assert!(
            store
                .room_scoped_join_denial_of_link(room_id, account_id, link_a)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .room_scoped_join_denial_of_link(room_id, account_id, link_b)
                .unwrap(),
            None
        );
        // The denied request again, through link A: still refused, and the request through B
        // stays.
        assert!(matches!(
            store.put_signed_room_scoped_join_request(
                room_id,
                &signed(room_id, account_id, t(1_000), "Ada")
            ),
            Err(RoomScopedJoinRequestError::Denied)
        ));
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .map(|request| request.link_operation_id),
            Some(link_b)
        );
        // A denial of link A never removes the pending request through link B.
        assert!(
            !store
                .deny_room_scoped_join_request(room_id, account_id, link_a, t(5_000))
                .unwrap()
        );
        assert!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .is_some()
        );
        // Membership makes every denial moot.
        assert!(
            store
                .remove_room_scoped_join_request(room_id, account_id)
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_join_denial(room_id, account_id).unwrap(),
            None
        );
    }

    /// A full room keeps its denials while replacing the earliest current pending request for
    /// a new one (LOW-6).
    #[test]
    fn a_full_room_keeps_its_denials_while_replacing_a_pending_request() {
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
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        assert!(
            store
                .deny_room_scoped_join_request(room_id, nth_account(0), link, now)
                .unwrap()
        );
        let newest = AccountId::from_bytes([0xAC; 32]);
        assert_eq!(
            store
                .put_signed_room_scoped_join_request(
                    room_id,
                    &signed(room_id, newest, now - 100, "Ada"),
                )
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted
        );
        assert!(
            store
                .room_scoped_join_denial(room_id, nth_account(0))
                .unwrap()
                .is_some()
        );
        let held = store.room_scoped_join_requests(room_id).unwrap();
        assert!(
            held.iter()
                .any(|request| request.requester_account_id == newest)
        );
        assert!(
            !held
                .iter()
                .any(|request| request.requester_account_id == nth_account(255)),
            "the newest request of the hottest link gives way"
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

    /// Only a signed request row reads as a request: a row of another
    /// version, the unsigned rows of builds before TH-36 among them, is
    /// corrupt, and so is a signed row of another requester.
    #[test]
    fn a_row_of_another_version_or_requester_is_corrupt() {
        let (room_id, account_id) = scope();
        let request = signed(room_id, account_id, 1_000, "Ada");
        let row = encode_signed_value(room_id, &request).unwrap();
        assert!(matches!(
            decode_value(account_id, &row),
            Ok(stored) if *stored.signed == request
        ));
        assert!(matches!(
            decode_value(AccountId::from_bytes([3; 32]), &row),
            Err(RoomScopedJoinRequestError::Corrupt)
        ));
        let mut unsigned = vec![0, 2];
        unsigned.extend_from_slice(&1_000_u64.to_be_bytes());
        unsigned.push(3);
        unsigned.extend_from_slice(b"Ada");
        unsigned.push(0);
        for version in [0_u8, 1, 2, 4, 5, 6] {
            unsigned[1] = version;
            assert!(matches!(
                decode_value(account_id, &unsigned),
                Err(RoomScopedJoinRequestError::Corrupt)
            ));
        }
        let mut other = row;
        other[1] = 2;
        assert!(matches!(
            decode_value(account_id, &other),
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
        signed_via(room_id, account_id, requested_at_ms, name, [7; 32])
    }

    fn signed_via(
        room_id: RoomId,
        account_id: AccountId,
        requested_at_ms: u64,
        name: &str,
        link: [u8; 32],
    ) -> SignedRoomJoinLinkRequest {
        use hub_core::{
            bounded::{BoundedBytes, BoundedString, BoundedVec},
            governance::{
                DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
            },
            ids::{DeviceId, GovernanceOpId, IrohEndpointId},
            room_join_link::RoomJoinLinkRequestStatement,
            wire::{
                Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion,
                X25519PublicKey,
            },
        };
        let device_id = DeviceId::from_bytes([9; 32]);
        let payload = encode_canonical_body(&DeviceAuthorizedPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([10; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([11; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([12; 32]),
        })
        .unwrap();
        SignedRoomJoinLinkRequest {
            statement: RoomJoinLinkRequestStatement {
                version: WireVersion::new(),
                room_id,
                requester_account_id: account_id,
                device_id,
                device_generation: 1,
                link_operation_id: RoomOperationId::from_bytes(link),
                requested_at_ms,
                display_name: Some(BoundedString::new(name.to_owned()).unwrap()),
                note: None,
                ext: Default::default(),
            },
            device_signature: Ed25519Signature::from_bytes([14; 64]),
            device_authorization: GovernanceEnvelope {
                signer: hub_core::governance::GovernanceSigner::Root,
                unsigned: GovernanceUnsigned {
                    version: WireVersion::new(),
                    governance_op_id: GovernanceOpId::from_bytes([15; 32]),
                    id_body: GovernanceOpIdBody {
                        ext: Default::default(),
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
            device_activation: None,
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
                .merge_room_scoped_join_request(room_id, &relayed(t(2_000), "Ada"))
                .unwrap()
        );
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &relayed(t(1_000), "Old"))
                .unwrap()
        );
        assert!(
            !store
                .merge_room_scoped_join_request(room_id, &relayed(t(2_000), "Same"))
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_join_request(room_id, account_id)
                .unwrap()
                .map(|stored| stored.signed),
            Some(Box::new(relayed(t(2_000), "Ada")))
        );
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        assert!(
            !store
                .deny_room_scoped_join_request(room_id, account_id, link, t(1_999))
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
                .deny_room_scoped_join_request(room_id, account_id, link, t(2_000))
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
        let first = signed(room_id, account_id, t(2_000), "Ada");
        store
            .put_signed_room_scoped_join_request(room_id, &first)
            .unwrap();
        store
            .deny_room_scoped_join_request(room_id, account_id, link, t(2_000))
            .unwrap();
        let again = signed(room_id, account_id, t(9_000), "Ada");
        assert!(matches!(
            store.put_signed_room_scoped_join_request_since(room_id, &again, Some(t(2_000))),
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
        let denied = signed(room_id, account_id, t(2_000), "Ada");
        store
            .merge_room_scoped_join_request(room_id, &denied)
            .unwrap();
        assert!(
            store
                .deny_room_scoped_join_request(room_id, account_id, link, t(2_000))
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_join_denial(room_id, account_id).unwrap(),
            Some(RoomScopedJoinDenial {
                link_operation_id: link,
                denied_through_ms: t(2_000)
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
        let mut elsewhere = signed(room_id, account_id, t(1_500), "Ada");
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
                t(1_500),
            )
            .unwrap();
        let later = signed(room_id, account_id, t(2_001), "Ada");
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
            Some(t(2_001))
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
                    t(1_000 + index as u64),
                )
                .unwrap();
        }
        let newcomer = signed(
            other_room,
            AccountId::from_bytes([0xee; 32]),
            t(5_000),
            "New",
        );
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
                .deny_room_scoped_join_request(room_id, nth_account(index), link, t(10_000))
                .unwrap();
        }
        let early = AccountId::from_bytes([0xaa; 32]);
        let denied = signed(room_id, early, t(1), "Early");
        store
            .merge_room_scoped_join_request(room_id, &denied)
            .unwrap();
        assert!(
            store
                .deny_room_scoped_join_request(room_id, early, link, t(1))
                .unwrap()
        );

        let newcomer = signed(room_id, AccountId::from_bytes([0xee; 32]), t(20_000), "New");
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
    /// A denial covers requests signed up to its time, and a request older than a request
    /// lifetime is stale anyway: past that the denial guards nothing. It no longer refuses the
    /// requester, no read shows it, and a full book gives its place first, even while the book
    /// holds current pending requests.
    #[test]
    fn a_denial_expires_a_request_lifetime_after_what_it_covers() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (room_id, account_id) = scope();
        let link = Some(RoomOperationId::from_bytes([7; 32]));
        let now = hub_core::time::unix_now_ms_saturating();
        let old = now - JOIN_REQUEST_TTL_MS - 60_000;
        store
            .deny_room_scoped_join_request(room_id, account_id, link, old)
            .unwrap();
        assert_eq!(
            store.room_scoped_join_denial(room_id, account_id).unwrap(),
            None
        );
        assert_eq!(
            store
                .room_scoped_join_denial_of_link(room_id, account_id, link)
                .unwrap(),
            None
        );
        let again = signed(room_id, account_id, now - 1_000, "Ada");
        assert_eq!(
            store
                .put_signed_room_scoped_join_request_since(room_id, &again, Some(old))
                .unwrap(),
            RoomScopedJoinRequestPut::Inserted,
            "an expired denial no longer refuses the requester"
        );

        // A full book of current requests and one expired denial gives the denial's place
        // before any request.
        let other = RoomId::from_bytes([0x31; 32]);
        store
            .deny_room_scoped_join_request(other, nth_account(0), link, old)
            .unwrap();
        for index in 1..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM {
            store
                .put_signed_room_scoped_join_request(
                    other,
                    &signed(
                        other,
                        nth_account(index),
                        now - 10_000 + index as u64,
                        "Ada",
                    ),
                )
                .unwrap();
        }
        let newcomer = AccountId::from_bytes([0xAD; 32]);
        store
            .put_signed_room_scoped_join_request(other, &signed(other, newcomer, now - 100, "New"))
            .unwrap();
        let held = store.room_scoped_join_requests(other).unwrap();
        assert_eq!(held.len(), MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM);
        assert!(
            (1..MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM).all(|index| held
                .iter()
                .any(|request| request.requester_account_id == nth_account(index))),
            "no current request gave way to the newcomer"
        );
    }
}
