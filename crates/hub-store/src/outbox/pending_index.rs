//! The pending-route index (A-9, schema 87): one row per pending outbox
//! delivery, keyed by its route and delivery id and holding its next retry
//! time. A route's retry sweep ranges over its own rows instead of reading the
//! whole outbox. A delivery's route never changes, so its meta alone names its
//! row. The index is derived from the outbox rows: the migration and the
//! deferred audit's repair rebuild it from them.

use super::*;
use redb::ReadableTableMetadata;

const PENDING_INDEX_KEY_BYTES: usize = 2 * AccountId::BYTE_LEN + DeliveryId::BYTE_LEN;

fn pending_index_key(
    from_account: AccountId,
    to_account: AccountId,
    delivery_id: DeliveryId,
) -> [u8; PENDING_INDEX_KEY_BYTES] {
    let mut key = [0_u8; PENDING_INDEX_KEY_BYTES];
    key[..32].copy_from_slice(from_account.as_bytes());
    key[32..64].copy_from_slice(to_account.as_bytes());
    key[64..].copy_from_slice(delivery_id.as_bytes());
    key
}

/// The first and last possible keys of one route's rows.
pub(super) fn pending_route_bounds(
    from_account: AccountId,
    to_account: AccountId,
) -> ([u8; PENDING_INDEX_KEY_BYTES], [u8; PENDING_INDEX_KEY_BYTES]) {
    (
        pending_index_key(from_account, to_account, DeliveryId::from_bytes([0; 16])),
        pending_index_key(from_account, to_account, DeliveryId::from_bytes([0xff; 16])),
    )
}

/// The sender account, recipient account and delivery id of an index row.
pub(super) fn decode_pending_index_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, DeliveryId), OutboxStoreError> {
    let key: &[u8; PENDING_INDEX_KEY_BYTES] = key
        .try_into()
        .map_err(|_| OutboxStoreError::Corrupt("outbox pending index key is invalid"))?;
    let mut from_account = [0_u8; AccountId::BYTE_LEN];
    from_account.copy_from_slice(&key[..32]);
    let mut to_account = [0_u8; AccountId::BYTE_LEN];
    to_account.copy_from_slice(&key[32..64]);
    let mut delivery_id = [0_u8; DeliveryId::BYTE_LEN];
    delivery_id.copy_from_slice(&key[64..]);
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
    let key = pending_index_key(meta.sender.account_id, meta.to_account, delivery_id);
    let mut index = write
        .open_table(schema::OUTBOX_PENDING_ROUTES)
        .map_err(StoreError::from)?;
    if meta.state == OutboxState::Pending {
        index
            .insert(key.as_slice(), meta.next_retry_at_ms)
            .map_err(StoreError::from)?;
    } else {
        index.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    Ok(())
}

/// Schema 87: builds the pending-route index from the outbox rows. A row that
/// does not decode is skipped rather than failing the open; the
/// delivery-history audit reports it after the open.
pub(crate) fn migrate_to_87_in_write(write: &redb::WriteTransaction) -> crate::StoreResult<()> {
    fill_pending_index(write)
}

/// Repair of the deferred pending-index audit: drops the index and rebuilds it
/// from the outbox rows that decode.
pub(crate) fn rebuild_pending_index(store: &Store) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    write.delete_table(schema::OUTBOX_PENDING_ROUTES)?;
    fill_pending_index(&write)?;
    write.commit()?;
    Ok(())
}

/// Checks that the index holds exactly one row for every pending outbox row
/// that decodes, with that row's next retry time. Outbox rows that do not
/// decode are left to the delivery-history audit.
pub(crate) fn audit_pending_index(database: &redb::Database) -> Result<(), OutboxStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
    let index = read
        .open_table(schema::OUTBOX_PENDING_ROUTES)
        .map_err(StoreError::from)?;
    let mut pending_count = 0_u64;
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let Some((key, next_retry_at_ms)) = decodable_pending_row(key.value(), value.value())
        else {
            continue;
        };
        pending_count += 1;
        let indexed = index.get(key.as_slice()).map_err(StoreError::from)?.ok_or(
            OutboxStoreError::Corrupt("pending delivery has no pending index row"),
        )?;
        if indexed.value() != next_retry_at_ms {
            return Err(OutboxStoreError::Corrupt(
                "pending index row has a stale retry time",
            ));
        }
    }
    if index.len().map_err(StoreError::from)? != pending_count {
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
    for entry in outbox.iter()? {
        let (key, value) = entry?;
        let Some((key, next_retry_at_ms)) = decodable_pending_row(key.value(), value.value())
        else {
            continue;
        };
        index.insert(key.as_slice(), next_retry_at_ms)?;
    }
    Ok(())
}

/// The index key and next retry time of a pending outbox row, or `None` for a
/// terminal row or one that does not decode.
fn decodable_pending_row(key: &[u8], value: &[u8]) -> Option<([u8; PENDING_INDEX_KEY_BYTES], u64)> {
    let delivery_id = DeliveryId::from_bytes(key.try_into().ok()?);
    let meta = decode_meta(value).ok()?;
    (meta.state == OutboxState::Pending).then(|| {
        (
            pending_index_key(meta.sender.account_id, meta.to_account, delivery_id),
            meta.next_retry_at_ms,
        )
    })
}
