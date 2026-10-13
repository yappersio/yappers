//! Bounded copied-deletion metadata: conversation/time index, count, and resumable backfill.

use super::{
    changes::{decode_change_key, tombstone_in_write},
    history::{LogSubject, remove_log_subject_in_write},
    keys::{CONVERSATION_KEY_BYTES, conversation_key, decode_conversation_key, delivery_index_key},
    model::MessageArchiveStoreError,
    sibling_changes::{COPIED_TOMBSTONE_WINDOW, CopiedTombstone, decode_copied_tombstone},
    usage::durable_write,
};
use crate::{Store, StoreError, StoreResult, schema};
use hub_core::ids::{AccountId, DeliveryId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use std::ops::Bound;

const BACKFILL_KEY: &[u8] = b"backfill";
const ORDER_BYTES: usize = CONVERSATION_KEY_BYTES + 8 + DeliveryId::BYTE_LEN;
pub(super) const BACKFILL_BATCH: usize = 512;

fn order_key(
    account: AccountId,
    peer: AccountId,
    deleted: u64,
    target: DeliveryId,
) -> [u8; ORDER_BYTES] {
    let mut key = [0; ORDER_BYTES];
    key[..CONVERSATION_KEY_BYTES].copy_from_slice(&conversation_key(account, peer));
    key[CONVERSATION_KEY_BYTES..CONVERSATION_KEY_BYTES + 8].copy_from_slice(&deleted.to_be_bytes());
    key[CONVERSATION_KEY_BYTES + 8..].copy_from_slice(target.as_bytes());
    key
}

fn decode_order(
    key: &[u8],
) -> Result<(AccountId, AccountId, u64, DeliveryId), MessageArchiveStoreError> {
    if key.len() != ORDER_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let (account, peer) = decode_conversation_key(&key[..CONVERSATION_KEY_BYTES])?;
    let deleted = u64::from_be_bytes(
        key[CONVERSATION_KEY_BYTES..CONVERSATION_KEY_BYTES + 8]
            .try_into()
            .unwrap(),
    );
    let target = DeliveryId::from_bytes(key[CONVERSATION_KEY_BYTES + 8..].try_into().unwrap());
    Ok((account, peer, deleted, target))
}

pub(crate) fn migrate_to_99_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)?;
    let mut order = write.open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)?;
    if write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?
        .len()?
        > 0
    {
        order.insert(BACKFILL_KEY, &[][..])?;
    }
    Ok(())
}

pub(super) fn pending(database: &redb::Database) -> Result<bool, MessageArchiveStoreError> {
    Ok(database
        .begin_read()
        .map_err(StoreError::from)?
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?
        .get(BACKFILL_KEY)
        .map_err(StoreError::from)?
        .is_some())
}

/// A retry advances a bounded batch in its own durable transaction, so returning Pending
/// cannot roll that progress back together with the caller's unadmitted deletion/clear.
pub(super) fn ensure_ready(store: &Store) -> Result<(), MessageArchiveStoreError> {
    if !pending(&store.database())? {
        return Ok(());
    }
    progress_backfill(store)?;
    if pending(&store.database())? {
        return Err(MessageArchiveStoreError::CopiedTombstoneIndexPending);
    }
    Ok(())
}

pub(super) fn progress_backfill(store: &Store) -> Result<(), MessageArchiveStoreError> {
    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    durable_write(&mut write)?;
    let cursor = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?
        .get(BACKFILL_KEY)
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let Some(cursor) = cursor else {
        return Ok(());
    };
    let rows = {
        let table = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
            .map_err(StoreError::from)?;
        let lower = if cursor.is_empty() {
            Bound::Unbounded
        } else {
            Bound::Excluded(cursor.as_slice())
        };
        table
            .range::<&[u8]>((lower, Bound::Unbounded))
            .map_err(StoreError::from)?
            .take(BACKFILL_BATCH)
            .map(|row| {
                row.map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
                    .map_err(StoreError::from)
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    for (key, value) in &rows {
        let (account, target) = decode_change_key(key)?;
        let tombstone = decode_copied_tombstone(value)?;
        index_in_write(&write, account, target, None, tombstone)?;
    }
    let mut order = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?;
    if rows.len() < BACKFILL_BATCH {
        order.remove(BACKFILL_KEY).map_err(StoreError::from)?;
    } else {
        order
            .insert(BACKFILL_KEY, rows.last().unwrap().0.as_slice())
            .map_err(StoreError::from)?;
    }
    drop(order);
    write.commit().map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn index_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
    previous: Option<CopiedTombstone>,
    current: CopiedTombstone,
) -> Result<(), MessageArchiveStoreError> {
    let key = order_key(
        account,
        current.peer_account_id,
        current.deleted_at_ms,
        target,
    );
    let mut order = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?;
    if let Some(previous) = previous {
        order
            .remove(
                order_key(
                    account,
                    previous.peer_account_id,
                    previous.deleted_at_ms,
                    target,
                )
                .as_slice(),
            )
            .map_err(StoreError::from)?;
    }
    let added = order
        .insert(key.as_slice(), &[][..])
        .map_err(StoreError::from)?
        .is_none();
    drop(order);
    if added && previous.is_none() {
        let key = conversation_key(account, current.peer_account_id);
        let mut counts = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)
            .map_err(StoreError::from)?;
        let count = counts
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map_or(0, |value| value.value());
        counts
            .insert(
                key.as_slice(),
                count
                    .checked_add(1)
                    .ok_or(MessageArchiveStoreError::SequenceExhausted)?,
            )
            .map_err(StoreError::from)?;
    }
    prune_window_in_write(write, account, current.peer_account_id)
}

pub(super) fn drop_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let tombstone = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?
        .get(delivery_index_key(account, target).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_copied_tombstone(value.value()))
        .transpose()?;
    let Some(tombstone) = tombstone else {
        return Ok(());
    };
    if tombstone.peer_account_id != peer {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?
        .remove(delivery_index_key(account, target).as_slice())
        .map_err(StoreError::from)?;
    let indexed = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?
        .remove(order_key(account, peer, tombstone.deleted_at_ms, target).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    if indexed {
        let key = conversation_key(account, peer);
        let mut counts = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)
            .map_err(StoreError::from)?;
        let count = counts
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map_or(0, |value| value.value());
        let next = count
            .checked_sub(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "copied tombstone count underflow",
            ))?;
        if next == 0 {
            counts.remove(key.as_slice()).map_err(StoreError::from)?;
        } else {
            counts
                .insert(key.as_slice(), next)
                .map_err(StoreError::from)?;
        }
    }
    if tombstone_in_write(write, account, target)?.is_none() {
        remove_log_subject_in_write(
            write,
            LogSubject::Delete {
                account_id: account,
                peer_account_id: peer,
                target,
            },
        )?;
    }
    Ok(())
}

fn prune_window_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    let conversation = conversation_key(account, peer);
    loop {
        let count = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)
            .map_err(StoreError::from)?
            .get(conversation.as_slice())
            .map_err(StoreError::from)?
            .map_or(0, |value| value.value());
        if count > COPIED_TOMBSTONE_WINDOW as u64 + 1 {
            return Err(MessageArchiveStoreError::Corrupt(
                "copied tombstone count exceeds its maintenance budget",
            ));
        }
        if count <= COPIED_TOMBSTONE_WINDOW as u64 {
            return Ok(());
        }
        let start = order_key(account, peer, 0, DeliveryId::from_bytes([0; 16]));
        let end = order_key(account, peer, u64::MAX, DeliveryId::from_bytes([255; 16]));
        let oldest = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
            .map_err(StoreError::from)?
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .map(|(key, _)| decode_order(key.value()))
            .transpose()?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "copied tombstone index is incomplete",
            ))?;
        drop_in_write(write, account, peer, oldest.3)?;
    }
}

pub(super) fn prune_floor_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    floor: u64,
) -> Result<(), MessageArchiveStoreError> {
    let start = order_key(account, peer, 0, DeliveryId::from_bytes([0; 16]));
    let end = order_key(account, peer, floor, DeliveryId::from_bytes([255; 16]));
    let rows = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .map(|row| {
            let (key, _) = row.map_err(StoreError::from)?;
            decode_order(key.value())
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (_, _, _, target) in rows {
        drop_in_write(write, account, peer, target)?;
    }
    Ok(())
}

/// Repair backstop visits at most 512 primary rows, and each pruning lookup ranges only
/// within that row's indexed conversation. It never scans an account once for each peer.
pub(super) fn repair_batch(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = {
        let table = write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
            .map_err(StoreError::from)?;
        let lower = cursor.as_deref().map_or(Bound::Unbounded, Bound::Excluded);
        table
            .range::<&[u8]>((lower, Bound::Unbounded))
            .map_err(StoreError::from)?
            .take(BACKFILL_BATCH)
            .map(|row| {
                row.map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
                    .map_err(StoreError::from)
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    for (key, value) in &rows {
        let (account, target) = decode_change_key(key)?;
        let tombstone = decode_copied_tombstone(value)?;
        let floor = write
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
            .map_err(StoreError::from)?
            .get(conversation_key(account, tombstone.peer_account_id).as_slice())
            .map_err(StoreError::from)?
            .map_or(0, |value| value.value());
        if tombstone.deleted_at_ms <= floor {
            drop_in_write(write, account, tombstone.peer_account_id, target)?;
        } else {
            index_in_write(write, account, target, None, tombstone)?;
        }
    }
    Ok((rows.len() == BACKFILL_BATCH).then(|| rows.last().unwrap().0.clone()))
}

pub(super) fn audit_index(read: &redb::ReadTransaction) -> Result<(), MessageArchiveStoreError> {
    let order = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
        .map_err(StoreError::from)?;
    if order.get(BACKFILL_KEY).map_err(StoreError::from)?.is_some() {
        return Err(MessageArchiveStoreError::CopiedTombstoneIndexPending);
    }
    let copied = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?;
    let counts = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)
        .map_err(StoreError::from)?;
    if order.len().map_err(StoreError::from)? != copied.len().map_err(StoreError::from)? {
        return Err(MessageArchiveStoreError::Corrupt(
            "copied tombstone index row count mismatch",
        ));
    }
    let mut conversation = None;
    let mut count = 0_u64;
    let mut conversations = 0;
    let finish = |key: &[u8], count: u64| -> Result<(), MessageArchiveStoreError> {
        if count > COPIED_TOMBSTONE_WINDOW as u64
            || counts
                .get(key)
                .map_err(StoreError::from)?
                .map(|value| value.value())
                != Some(count)
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "copied tombstone conversation count mismatch",
            ));
        }
        Ok(())
    };
    for row in order.iter().map_err(StoreError::from)? {
        let (key, _) = row.map_err(StoreError::from)?;
        let (account, peer, deleted, target) = decode_order(key.value())?;
        let value = copied
            .get(delivery_index_key(account, target).as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "copied tombstone index names no row",
            ))?;
        let stored = decode_copied_tombstone(value.value())?;
        if stored.peer_account_id != peer || stored.deleted_at_ms != deleted {
            return Err(MessageArchiveStoreError::Corrupt(
                "copied tombstone index does not match its row",
            ));
        }
        let next = conversation_key(account, peer);
        if conversation != Some(next) {
            if let Some(key) = conversation {
                finish(&key, count)?;
                conversations += 1;
            }
            conversation = Some(next);
            count = 0;
        }
        count += 1;
    }
    if let Some(key) = conversation {
        finish(&key, count)?;
        conversations += 1;
    }
    if counts.len().map_err(StoreError::from)? != conversations {
        return Err(MessageArchiveStoreError::Corrupt(
            "copied tombstone count table mismatch",
        ));
    }
    Ok(())
}
