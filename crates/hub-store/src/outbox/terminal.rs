//! The terminal-delivery index (R-DELIV-1, schema 78): one empty row per
//! terminal outbox delivery, keyed by its terminal time and delivery id. The
//! first row is the delivery terminal-history pruning removes next, and the
//! table's length is the terminal count, so a terminal transition never reads
//! the other outbox rows. The index is derived from the outbox rows: the
//! migration and the deferred audit's repair rebuild it from them.

use super::*;
use redb::ReadableTableMetadata;

const TERMINAL_INDEX_KEY_BYTES: usize = 8 + DeliveryId::BYTE_LEN;
const TERMINAL_INDEX_VALUE: &[u8] = &[];

pub(super) fn terminal_index_key(
    terminal_at_ms: u64,
    delivery_id: DeliveryId,
) -> [u8; TERMINAL_INDEX_KEY_BYTES] {
    let mut key = [0_u8; TERMINAL_INDEX_KEY_BYTES];
    key[..8].copy_from_slice(&terminal_at_ms.to_be_bytes());
    key[8..].copy_from_slice(delivery_id.as_bytes());
    key
}

pub(super) fn decode_terminal_index_row(
    key: &[u8],
    value: &[u8],
) -> Result<(u64, DeliveryId), OutboxStoreError> {
    note_history_row_read();
    if key.len() != TERMINAL_INDEX_KEY_BYTES || !value.is_empty() {
        return Err(OutboxStoreError::Corrupt(
            "outbox terminal index row is invalid",
        ));
    }
    Ok((
        u64::from_be_bytes(key[..8].try_into().expect("fixed terminal time")),
        DeliveryId::from_bytes(key[8..].try_into().expect("fixed terminal delivery id")),
    ))
}

/// Records `delivery_id` as terminal at `terminal_at_ms`, in the transaction
/// that writes its terminal outbox row.
pub(super) fn insert_terminal_index(
    terminal_index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    terminal_at_ms: u64,
    delivery_id: DeliveryId,
) -> Result<(), OutboxStoreError> {
    let key = terminal_index_key(terminal_at_ms, delivery_id);
    if terminal_index
        .insert(key.as_slice(), TERMINAL_INDEX_VALUE)
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox terminal index row already exists for pending delivery",
        ));
    }
    Ok(())
}

/// Schema 78: builds the terminal index from the outbox rows. A row that does
/// not decode is skipped rather than failing the open; the delivery-history
/// audit reports it after the open.
pub(crate) fn migrate_to_78_in_write(write: &redb::WriteTransaction) -> crate::StoreResult<()> {
    fill_terminal_index(write)
}

/// Repair of the deferred terminal-index audit: drops the index and rebuilds
/// it from the outbox rows that decode.
pub(crate) fn rebuild_terminal_index(store: &Store) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    write.delete_table(schema::OUTBOX_TERMINAL_INDEX)?;
    fill_terminal_index(&write)?;
    write.commit()?;
    Ok(())
}

/// Checks that the index holds exactly one empty row for every terminal
/// outbox row that decodes, under that row's terminal time. Outbox rows that
/// do not decode are left to the delivery-history audit.
pub(crate) fn audit_terminal_index(database: &redb::Database) -> Result<(), OutboxStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
    let terminal_index = read
        .open_table(schema::OUTBOX_TERMINAL_INDEX)
        .map_err(StoreError::from)?;
    let mut terminal_count = 0_u64;
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let Some((delivery_id, terminal_at_ms)) =
            decodable_terminal_row(key.value(), value.value())
        else {
            continue;
        };
        terminal_count += 1;
        let row = terminal_index
            .get(terminal_index_key(terminal_at_ms, delivery_id).as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "terminal delivery has no terminal index row",
            ))?;
        if !row.value().is_empty() {
            return Err(OutboxStoreError::Corrupt(
                "outbox terminal index row is invalid",
            ));
        }
    }
    if terminal_index.len().map_err(StoreError::from)? != terminal_count {
        return Err(OutboxStoreError::Corrupt(
            "outbox terminal index holds a row of no terminal delivery",
        ));
    }
    Ok(())
}

/// Writes the index row of every terminal outbox row that decodes.
fn fill_terminal_index(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let outbox = write.open_table(schema::OUTBOX)?;
    let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
    for entry in outbox.iter()? {
        let (key, value) = entry?;
        let Some((delivery_id, terminal_at_ms)) =
            decodable_terminal_row(key.value(), value.value())
        else {
            continue;
        };
        terminal_index.insert(
            terminal_index_key(terminal_at_ms, delivery_id).as_slice(),
            TERMINAL_INDEX_VALUE,
        )?;
    }
    Ok(())
}

/// The delivery id and terminal time of a terminal outbox row, or `None` for a
/// pending row or one that does not decode.
fn decodable_terminal_row(key: &[u8], value: &[u8]) -> Option<(DeliveryId, u64)> {
    let delivery_id = DeliveryId::from_bytes(key.try_into().ok()?);
    let terminal_at_ms = decode_meta(value).ok()?.terminal_at_ms?;
    Some((delivery_id, terminal_at_ms))
}
