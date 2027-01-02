//! The pending-route index (A-9, schema 87): one row per pending outbox
//! delivery, keyed by its route, its queue sequence and its delivery id and
//! holding its next retry time. A route's retry sweep ranges over its own rows
//! instead of reading the whole outbox, in the order they were queued (schema
//! 136: the random delivery id alone sent a burst out of order). A delivery's
//! route and queue sequence never change, so its meta alone names its row. A second index holds the same rows by sender and next retry time, for a
//! sender's earliest retry. Both are derived from the outbox rows: the deferred
//! audit's repair rebuilds them from them.

use super::*;
use redb::ReadableTableMetadata;

pub(super) const PENDING_INDEX_KEY_BYTES: usize =
    2 * AccountId::BYTE_LEN + 8 + DeliveryId::BYTE_LEN;
const PENDING_DUE_KEY_BYTES: usize = AccountId::BYTE_LEN + 8 + DeliveryId::BYTE_LEN;

/// A pending delivery's row in the due index: its sender account, then its next retry time, so
/// a sender's rows are in retry order.
fn pending_due_key(
    from_account: AccountId,
    next_retry_at_ms: u64,
    delivery_id: DeliveryId,
) -> [u8; PENDING_DUE_KEY_BYTES] {
    let mut key = [0_u8; PENDING_DUE_KEY_BYTES];
    key[..32].copy_from_slice(from_account.as_bytes());
    key[32..40].copy_from_slice(&next_retry_at_ms.to_be_bytes());
    key[40..].copy_from_slice(delivery_id.as_bytes());
    key
}

/// What one route may hold pending before a mini app's updates to it wait: a friend offline
/// for hours would otherwise collect every update a busy Yapp writes. Past it the author is
/// told to slow down (`TooFast`), as its pace does, and the Yapp writes again later.
///
/// bound: live -- pending deliveries of one route; a mini app update past it is refused.
pub(crate) const APP_UPDATE_ROUTE_PENDING: usize = 256;
/// What the outbox keeps for everything but mini app updates: they stop this far below the
/// count and byte caps, so a user's own messages are never refused for app traffic.
const APP_UPDATE_HEADROOM_DELIVERIES: u64 = MAX_PENDING_DELIVERIES / 5;
const APP_UPDATE_HEADROOM_BYTES: u64 = MAX_PENDING_BYTES / 5;

/// Whether a mini app update from `local` to `peer` fits now: its route holds fewer than
/// [`APP_UPDATE_ROUTE_PENDING`] pending deliveries and the outbox is below its caps less the
/// headroom kept for messages. It reads one usage row and at most that many index keys.
pub(crate) fn app_update_has_room_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, OutboxStoreError> {
    let usage = write
        .open_table(schema::OUTBOX_USAGE)?
        .get(USAGE_KEY)?
        .map(|value| decode_usage(value.value()))
        .transpose()?
        .unwrap_or_default();
    if usage.count >= MAX_PENDING_DELIVERIES - APP_UPDATE_HEADROOM_DELIVERIES
        || usage.bytes >= MAX_PENDING_BYTES - APP_UPDATE_HEADROOM_BYTES
    {
        return Ok(false);
    }
    let (start, end) = pending_route_bounds(local, peer);
    let index = write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    let mut held = 0;
    for row in index.range(start.as_slice()..=end.as_slice())? {
        row?;
        held += 1;
        if held >= APP_UPDATE_ROUTE_PENDING {
            return Ok(false);
        }
    }
    Ok(true)
}

impl OutboxRepository<'_> {
    /// Whether the route to `peer` takes another mini app update now
    /// ([`app_update_has_room_in_write`]). Nothing is written.
    pub fn app_update_has_room(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, OutboxStoreError> {
        let write = self.store.database().begin_write()?;
        let room = app_update_has_room_in_write(&write, local, peer);
        write.abort()?;
        room
    }
}

/// Retirement may not strand owned controls, including future retry rows: whether the route
/// from `local` to `peer` holds a pending friend decision. REL-11: the whole route is read, so
/// any number of pending messages (which retirement cancels) never holds it; only a decision
/// does. An unfriend is rare and the route is bounded by the outbox's own caps.
pub(crate) fn retirement_blocked_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, OutboxStoreError> {
    let (start, end) = pending_route_bounds(local, peer);
    let index = write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    let outbox = write.open_table(schema::OUTBOX)?;
    let revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
    for row in index.range(start.as_slice()..=end.as_slice())? {
        let (key, deadline) = row?;
        let (sender, recipient, id) = decode_pending_index_key(key.value())?;
        let meta = outbox
            .get(id.as_bytes().as_slice())?
            .ok_or(OutboxStoreError::Corrupt(
                "pending retirement route has no delivery",
            ))?;
        let meta = decode_meta(meta.value())?;
        if sender != local
            || recipient != peer
            || meta.sender.account_id != local
            || meta.to_account != peer
            || meta.state != OutboxState::Pending
            || meta.next_retry_at_ms != deadline.value()
        {
            return Err(OutboxStoreError::Corrupt(
                "pending retirement route mismatches delivery",
            ));
        }
        let encoded = revisions
            .get(revision_key(id, meta.active_revision).as_slice())?
            .ok_or(OutboxStoreError::Corrupt(
                "pending retirement revision is missing",
            ))?;
        let envelope = decode_revision(encoded.value())?;
        if envelope.from_account != local
            || envelope.to_account != peer
            || envelope.delivery_id != id
        {
            return Err(OutboxStoreError::Corrupt(
                "pending retirement envelope mismatches route",
            ));
        }
        if envelope.kind == PacketKind::FRIEND_DECISION {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Continuation within one sender's pending rows. It carries no delivery metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingRouteCursor(pub(super) [u8; PENDING_INDEX_KEY_BYTES]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRoutePeerPage {
    pub peers: Vec<AccountId>,
    /// Actual index rows examined, including future deadlines filtered out.
    pub examined_rows: usize,
    /// None at the end of this sender's prefix; the next sweep starts at its beginning.
    pub next_cursor: Option<PendingRouteCursor>,
}

impl OutboxRepository<'_> {
    /// The earliest next retry time of `local`'s pending deliveries, from one index row: what a
    /// retry runtime sleeps until when it has nothing due.
    pub fn earliest_pending_retry_at(
        &self,
        local: AccountId,
    ) -> Result<Option<u64>, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let due = read.open_table(schema::OUTBOX_PENDING_DUE)?;
        let start = pending_due_key(local, 0, DeliveryId::from_bytes([0; 16]));
        let end = pending_due_key(local, u64::MAX, DeliveryId::from_bytes([0xff; 16]));
        due.range(start.as_slice()..=end.as_slice())?
            .next()
            .transpose()
            .map_err(StoreError::from)
            .map(|row| row.map(|(_, next_retry_at_ms)| next_retry_at_ms.value()))
            .map_err(OutboxStoreError::from)
    }

    /// One bounded page of a peer's pending deliveries in queue order, independent of retry
    /// deadlines/history.
    pub fn pending_route_page(
        &self,
        local: AccountId,
        peer: AccountId,
        after: Option<PendingRouteCursor>,
        limit: usize,
    ) -> Result<(Vec<OutboxDelivery>, Option<PendingRouteCursor>), OutboxStoreError> {
        if limit == 0 || limit > 100 {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let (start, end) = pending_route_bounds(local, peer);
        // A cursor from another route cannot escape the requested prefix.
        let after_key = after
            .map(|cursor| cursor.0)
            .filter(|key| *key >= start && *key <= end);
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::OUTBOX_PENDING_ROUTES)?;
        use std::ops::Bound::{Excluded, Included};
        let lower = after_key
            .as_ref()
            .map_or(Included(start.as_slice()), |key| Excluded(key.as_slice()));
        let mut keys = Vec::new();
        for row in index
            .range::<&[u8]>((lower, Included(end.as_slice())))?
            .take(limit + 1)
        {
            keys.push(index_key(row?.0.value())?);
        }
        let next = (keys.len() > limit).then(|| PendingRouteCursor(keys[limit - 1]));
        keys.truncate(limit);
        let ids = keys
            .iter()
            .map(|key| decode_pending_index_key(key).map(|(_, _, id)| id))
            .collect::<Result<Vec<_>, _>>()?;
        drop(index);
        drop(read);
        let mut deliveries = Vec::new();
        for id in ids {
            if let Some(delivery) = self.get(id)?
                && delivery.state == OutboxState::Pending
                && delivery.envelope.from_account == local
                && delivery.envelope.to_account == peer
            {
                deliveries.push(delivery);
            }
        }
        Ok((deliveries, next))
    }

    pub fn due_route_peers(
        &self,
        local: AccountId,
        now_ms: u64,
        limit: usize,
        examined_budget: usize,
        cursor: Option<PendingRouteCursor>,
    ) -> Result<PendingRoutePeerPage, OutboxStoreError> {
        self.pending_route_peer_page(local, Some(now_ms), limit, examined_budget, cursor)
    }

    /// Recovery may reset backoff, so it selects pending routes regardless of their deadline.
    pub fn pending_route_peers(
        &self,
        local: AccountId,
        limit: usize,
        examined_budget: usize,
        cursor: Option<PendingRouteCursor>,
    ) -> Result<PendingRoutePeerPage, OutboxStoreError> {
        self.pending_route_peer_page(local, None, limit, examined_budget, cursor)
    }

    fn pending_route_peer_page(
        &self,
        local: AccountId,
        due_at: Option<u64>,
        limit: usize,
        examined_budget: usize,
        cursor: Option<PendingRouteCursor>,
    ) -> Result<PendingRoutePeerPage, OutboxStoreError> {
        if limit == 0 || limit > 100 || examined_budget == 0 || examined_budget > 256 {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let start = pending_index_key(
            local,
            AccountId::from_bytes([0; 32]),
            0,
            DeliveryId::from_bytes([0; 16]),
        );
        let end = pending_index_key(
            local,
            AccountId::from_bytes([0xff; 32]),
            u64::MAX,
            DeliveryId::from_bytes([0xff; 16]),
        );
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::OUTBOX_PENDING_ROUTES)?;
        // A cursor from another sender cannot escape the requested prefix.
        let mut after = cursor
            .map(|cursor| cursor.0)
            .filter(|key| *key >= start && *key <= end);
        let mut page = PendingRoutePeerPage {
            peers: Vec::new(),
            examined_rows: 0,
            next_cursor: None,
        };
        while page.examined_rows < examined_budget && page.peers.len() < limit {
            use std::ops::Bound::{Excluded, Included};
            let lower = after
                .as_ref()
                .map_or(Included(start.as_slice()), |key| Excluded(key.as_slice()));
            let mut rows = index.range::<&[u8]>((lower, Included(end.as_slice())))?;
            let Some(row) = rows.next() else {
                page.next_cursor = None;
                return Ok(page);
            };
            let (key, deadline) = row?;
            page.examined_rows += 1;
            let (_, peer, _) = decode_pending_index_key(key.value())?;
            after = Some(index_key(key.value())?);
            if due_at.is_none_or(|now| deadline.value() <= now) {
                page.peers.push(peer);
                // The owner flushes this route, so skip its remaining rows without decoding them.
                after = Some(pending_route_bounds(local, peer).1);
            }
            page.next_cursor = after.map(PendingRouteCursor);
        }
        Ok(page)
    }
}

/// A pending delivery's row in the route index: its route, then its queue sequence, so a
/// route's rows are in the order they were queued; the delivery id only makes the key unique.
fn pending_index_key(
    from_account: AccountId,
    to_account: AccountId,
    queue_seq: u64,
    delivery_id: DeliveryId,
) -> [u8; PENDING_INDEX_KEY_BYTES] {
    let mut key = [0_u8; PENDING_INDEX_KEY_BYTES];
    key[..32].copy_from_slice(from_account.as_bytes());
    key[32..64].copy_from_slice(to_account.as_bytes());
    key[64..72].copy_from_slice(&queue_seq.to_be_bytes());
    key[72..].copy_from_slice(delivery_id.as_bytes());
    key
}

/// The route index key of the delivery `meta` describes.
fn meta_index_key(delivery_id: DeliveryId, meta: &DeliveryMeta) -> [u8; PENDING_INDEX_KEY_BYTES] {
    pending_index_key(
        meta.sender.account_id,
        meta.to_account,
        meta.queue_seq,
        delivery_id,
    )
}

/// The first and last possible keys of one sender's rows, over every route.
pub(super) fn sender_bounds(
    from_account: AccountId,
) -> ([u8; PENDING_INDEX_KEY_BYTES], [u8; PENDING_INDEX_KEY_BYTES]) {
    (
        pending_index_key(
            from_account,
            AccountId::from_bytes([0; 32]),
            0,
            DeliveryId::from_bytes([0; 16]),
        ),
        pending_index_key(
            from_account,
            AccountId::from_bytes([0xff; 32]),
            u64::MAX,
            DeliveryId::from_bytes([0xff; 16]),
        ),
    )
}

/// The first and last possible keys of one route's rows.
pub(super) fn pending_route_bounds(
    from_account: AccountId,
    to_account: AccountId,
) -> ([u8; PENDING_INDEX_KEY_BYTES], [u8; PENDING_INDEX_KEY_BYTES]) {
    (
        pending_index_key(from_account, to_account, 0, DeliveryId::from_bytes([0; 16])),
        pending_index_key(
            from_account,
            to_account,
            u64::MAX,
            DeliveryId::from_bytes([0xff; 16]),
        ),
    )
}

/// A stored route index key, checked for its size.
pub(super) fn index_key(key: &[u8]) -> Result<[u8; PENDING_INDEX_KEY_BYTES], OutboxStoreError> {
    key.try_into()
        .map_err(|_| OutboxStoreError::Corrupt("outbox pending index key is invalid"))
}

/// The sender account, recipient account and delivery id of an index row.
pub(super) fn decode_pending_index_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, DeliveryId), OutboxStoreError> {
    let key = &index_key(key)?;
    let mut from_account = [0_u8; AccountId::BYTE_LEN];
    from_account.copy_from_slice(&key[..32]);
    let mut to_account = [0_u8; AccountId::BYTE_LEN];
    to_account.copy_from_slice(&key[32..64]);
    let mut delivery_id = [0_u8; DeliveryId::BYTE_LEN];
    delivery_id.copy_from_slice(&key[72..]);
    Ok((
        AccountId::from_bytes(from_account),
        AccountId::from_bytes(to_account),
        DeliveryId::from_bytes(delivery_id),
    ))
}

/// Writes the delivery's row as its meta now stands: present with its next
/// retry time while it is pending, absent once it is terminal. Every write of a
/// delivery's state or retry time calls this in the same transaction.
pub(super) fn reindex_pending_in_write(
    write: &redb::WriteTransaction,
    delivery_id: DeliveryId,
    meta: &DeliveryMeta,
) -> Result<(), OutboxStoreError> {
    if meta.state != OutboxState::Pending {
        crate::pins::dm_cleanup::delivery_settled(write, meta.sender.account_id, delivery_id)?;
    }
    let key = meta_index_key(delivery_id, meta);
    let mut index = write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    let previous = if meta.state == OutboxState::Pending {
        index.insert(key.as_slice(), meta.next_retry_at_ms)?
    } else {
        index.remove(key.as_slice())?
    }
    .map(|previous| previous.value());
    let mut due = write.open_table(schema::OUTBOX_PENDING_DUE)?;
    if let Some(previous) = previous {
        due.remove(pending_due_key(meta.sender.account_id, previous, delivery_id).as_slice())?;
    }
    if meta.state == OutboxState::Pending {
        due.insert(
            pending_due_key(meta.sender.account_id, meta.next_retry_at_ms, delivery_id).as_slice(),
            meta.next_retry_at_ms,
        )?;
    }
    Ok(())
}

/// Repair of the deferred pending-index audit: drops the index and rebuilds it
/// from the outbox rows that decode.
pub(crate) fn rebuild_pending_index(store: &Store) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    write.delete_table(schema::OUTBOX_PENDING_ROUTES)?;
    write.delete_table(schema::OUTBOX_PENDING_DUE)?;
    fill_pending_index(&write)?;
    write.commit()?;
    Ok(())
}

/// Checks that the index holds exactly one row for every pending outbox row
/// that decodes, with that row's next retry time. Outbox rows that do not
/// decode are left to the delivery-history audit.
pub(crate) fn audit_pending_index(database: &redb::Database) -> Result<(), OutboxStoreError> {
    let read = database.begin_read()?;
    let outbox = read.open_table(schema::OUTBOX)?;
    let index = read.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    let due = read.open_table(schema::OUTBOX_PENDING_DUE)?;
    let mut pending_count = 0_u64;
    for entry in outbox.iter()? {
        let (key, value) = entry?;
        let Some((key, next_retry_at_ms)) = decodable_pending_row(key.value(), value.value())
        else {
            continue;
        };
        pending_count += 1;
        let (from_account, _, delivery_id) = decode_pending_index_key(&key)?;
        if due
            .get(pending_due_key(from_account, next_retry_at_ms, delivery_id).as_slice())?
            .is_none()
        {
            return Err(OutboxStoreError::Corrupt(
                "pending delivery has no due index row",
            ));
        }
        let indexed = index.get(key.as_slice())?.ok_or(OutboxStoreError::Corrupt(
            "pending delivery has no pending index row",
        ))?;
        if indexed.value() != next_retry_at_ms {
            return Err(OutboxStoreError::Corrupt(
                "pending index row has a stale retry time",
            ));
        }
    }
    if index.len()? != pending_count || due.len()? != pending_count {
        return Err(OutboxStoreError::Corrupt(
            "pending index holds a row of no pending delivery",
        ));
    }
    Ok(())
}

/// Writes the index row of every pending outbox row that decodes.
fn fill_pending_index(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let outbox = write.open_table(schema::OUTBOX)?;
    let mut index = write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    let mut due = write.open_table(schema::OUTBOX_PENDING_DUE)?;
    for entry in outbox.iter()? {
        let (key, value) = entry?;
        let Some((key, next_retry_at_ms)) = decodable_pending_row(key.value(), value.value())
        else {
            continue;
        };
        index.insert(key.as_slice(), next_retry_at_ms)?;
        let (from_account, _, delivery_id) = decode_pending_index_key(&key)
            .map_err(|_| StoreError::Corrupt("outbox pending index key is invalid"))?;
        due.insert(
            pending_due_key(from_account, next_retry_at_ms, delivery_id).as_slice(),
            next_retry_at_ms,
        )?;
    }
    Ok(())
}

/// The index key and next retry time of a pending outbox row, or `None` for a
/// terminal row or one that does not decode.
fn decodable_pending_row(key: &[u8], value: &[u8]) -> Option<([u8; PENDING_INDEX_KEY_BYTES], u64)> {
    let delivery_id = DeliveryId::from_bytes(key.try_into().ok()?);
    let meta = decode_meta(value).ok()?;
    (meta.state == OutboxState::Pending)
        .then(|| (meta_index_key(delivery_id, &meta), meta.next_retry_at_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(store: &Store, local: AccountId, rows: &[(AccountId, u16, u64)]) {
        let write = store.database().begin_write().unwrap();
        {
            let mut index = write.open_table(schema::OUTBOX_PENDING_ROUTES).unwrap();
            for &(peer, number, deadline) in rows {
                let mut id = [0; 16];
                id[..2].copy_from_slice(&number.to_be_bytes());
                let key = pending_index_key(local, peer, 1, DeliveryId::from_bytes(id));
                index.insert(key.as_slice(), deadline).unwrap();
            }
        }
        write.commit().unwrap();
    }

    #[test]
    fn due_peer_pages_bound_examined_rows_and_reach_a_sparse_tail_after_future_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let future_peer = AccountId::from_bytes([2; 32]);
        let due_peer = AccountId::from_bytes([3; 32]);
        let mut rows = (0..257).map(|n| (future_peer, n, 1000)).collect::<Vec<_>>();
        rows.push((due_peer, 1, 10));
        seed(&store, local, &rows);
        let mut cursor = None;
        let mut examined = Vec::new();
        let mut peers = Vec::new();
        for _ in 0..3 {
            let page = store
                .outbox()
                .due_route_peers(local, 10, 8, 128, cursor)
                .unwrap();
            assert!(page.examined_rows <= 128);
            examined.push(page.examined_rows);
            peers.extend(page.peers);
            cursor = page.next_cursor;
        }
        assert_eq!(examined, [128, 128, 2]);
        assert_eq!(peers, [due_peer]);
        assert_eq!(cursor, None);
        let wrapped = store
            .outbox()
            .due_route_peers(local, 1000, 8, 128, cursor)
            .unwrap();
        assert_eq!(wrapped.peers, [future_peer, due_peer]);
        assert_eq!(wrapped.examined_rows, 2);
    }

    #[test]
    fn full_output_continues_at_the_next_peer_and_cursors_stay_sender_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let other = AccountId::from_bytes([9; 32]);
        let rows = (1_u8..=20)
            .flat_map(|p| (0..40).map(move |n| (AccountId::from_bytes([p; 32]), n, 0)))
            .collect::<Vec<_>>();
        seed(&store, local, &rows);
        let first = store
            .outbox()
            .due_route_peers(local, 0, 8, 128, None)
            .unwrap();
        assert_eq!(first.peers.len(), 8);
        assert_eq!(first.examined_rows, 8);
        let second = store
            .outbox()
            .due_route_peers(local, 0, 8, 128, first.next_cursor)
            .unwrap();
        assert_eq!(
            second.peers,
            (9..=16)
                .map(|p| AccountId::from_bytes([p; 32]))
                .collect::<Vec<_>>()
        );
        let third = store
            .outbox()
            .due_route_peers(local, 0, 8, 128, second.next_cursor)
            .unwrap();
        assert_eq!(
            third.peers,
            (17..=20)
                .map(|p| AccountId::from_bytes([p; 32]))
                .collect::<Vec<_>>()
        );
        assert_eq!(third.next_cursor, None);
        let foreign = store
            .outbox()
            .due_route_peers(other, u64::MAX, 8, 128, first.next_cursor)
            .unwrap();
        assert!(foreign.peers.is_empty());
        assert_eq!(foreign.examined_rows, 0);
        seed(&store, other, &[(AccountId::from_bytes([2; 32]), 1, 500)]);
        let pending = store
            .outbox()
            .pending_route_peers(other, 8, 128, first.next_cursor)
            .unwrap();
        assert_eq!(pending.peers, [AccountId::from_bytes([2; 32])]);
        assert!(
            store
                .outbox()
                .due_route_peers(other, 499, 8, 128, None)
                .unwrap()
                .peers
                .is_empty()
        );
    }
}
