use hub_core::ids::PacketId;
use redb::ReadableTable;

use crate::{StoreError, StoreResult, schema};

use super::{
    codec::decode_inbox_record,
    persistence::packet_key,
    repository::{InboxStoreError, PACKET_KEY_PREFIX, ProcessingState},
};

const INDEX_KEY_BYTES: usize = 8 + 32;
const INDEX_VALUE_VERSION: u16 = 1;
const INDEX_VALUE_BYTES: usize = 2 + 8 + 32;

type IndexEntry = ([u8; INDEX_KEY_BYTES], [u8; INDEX_VALUE_BYTES]);

pub(crate) fn compaction_index_key(
    received_at_ms: u64,
    packet_id: PacketId,
) -> [u8; INDEX_KEY_BYTES] {
    let mut key = [0_u8; INDEX_KEY_BYTES];
    key[..8].copy_from_slice(&received_at_ms.to_be_bytes());
    key[8..].copy_from_slice(packet_id.as_bytes());
    key
}

pub(crate) fn decode_compaction_index_key(key: &[u8]) -> Result<(u64, PacketId), InboxStoreError> {
    if key.len() != INDEX_KEY_BYTES {
        return Err(InboxStoreError::Corrupt(
            "inbox compaction index key length is invalid",
        ));
    }
    Ok((
        u64::from_be_bytes(
            key[..8]
                .try_into()
                .expect("inbox compaction received-at slice is fixed"),
        ),
        PacketId::from_bytes(
            key[8..]
                .try_into()
                .expect("inbox compaction packet-id slice is fixed"),
        ),
    ))
}

pub(crate) fn encode_compaction_index_value(
    received_at_ms: u64,
    packet_id: PacketId,
) -> [u8; INDEX_VALUE_BYTES] {
    let mut value = [0_u8; INDEX_VALUE_BYTES];
    value[..2].copy_from_slice(&INDEX_VALUE_VERSION.to_be_bytes());
    value[2..10].copy_from_slice(&received_at_ms.to_be_bytes());
    value[10..].copy_from_slice(packet_id.as_bytes());
    value
}

pub(crate) fn decode_compaction_index_value(
    value: &[u8],
) -> Result<(u64, PacketId), InboxStoreError> {
    if value.len() != INDEX_VALUE_BYTES
        || u16::from_be_bytes(
            value[..2]
                .try_into()
                .expect("inbox compaction version slice is fixed"),
        ) != INDEX_VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt(
            "inbox compaction index value is invalid",
        ));
    }
    Ok((
        u64::from_be_bytes(
            value[2..10]
                .try_into()
                .expect("inbox compaction received-at slice is fixed"),
        ),
        PacketId::from_bytes(
            value[10..]
                .try_into()
                .expect("inbox compaction packet-id slice is fixed"),
        ),
    ))
}

pub(crate) fn insert_compaction_row_in_write(
    write: &redb::WriteTransaction,
    received_at_ms: u64,
    packet_id: PacketId,
) -> Result<(), InboxStoreError> {
    let key = compaction_index_key(received_at_ms, packet_id);
    let value = encode_compaction_index_value(received_at_ms, packet_id);
    let mut index = write
        .open_table(schema::INBOX_COMPACTION)
        .map_err(StoreError::from)?;
    if index
        .insert(key.as_slice(), value.as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(InboxStoreError::Corrupt(
            "inbox compaction index row already exists",
        ));
    }
    Ok(())
}

pub(crate) fn initialize_or_repair_compaction_index_in_write(
    write: &redb::WriteTransaction,
) -> StoreResult<()> {
    let entries = derive_compaction_index_in_write(write).map_err(|error| match error {
        InboxStoreError::Store(error) => error,
        _ => StoreError::Corrupt("inbox compaction index initialization failed"),
    })?;
    clear_compaction_index_in_write(write)?;
    let mut index = write.open_table(schema::INBOX_COMPACTION)?;
    for (key, value) in entries {
        index.insert(key.as_slice(), value.as_slice())?;
    }
    Ok(())
}

fn derive_compaction_index_in_write(
    write: &redb::WriteTransaction,
) -> Result<Vec<IndexEntry>, InboxStoreError> {
    let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
    let mut entries = Vec::new();
    for entry in inbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().first() != Some(&PACKET_KEY_PREFIX) {
            continue;
        }
        let record = decode_inbox_record(value.value())?;
        let packet_id = record.envelope.packet_id;
        if packet_key(packet_id).as_slice() != key.value() {
            return Err(InboxStoreError::Corrupt(
                "inbox compaction index packet key disagrees",
            ));
        }
        if record.processing != ProcessingState::Processed {
            continue;
        }
        let received_at_ms = record.receipt.unsigned.received_at_ms;
        entries.push((
            compaction_index_key(received_at_ms, packet_id),
            encode_compaction_index_value(received_at_ms, packet_id),
        ));
    }
    Ok(entries)
}

fn clear_compaction_index_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    let mut index = write.open_table(schema::INBOX_COMPACTION)?;
    let keys = index
        .iter()?
        .map(|entry| {
            let (key, _) = entry?;
            Ok(key.value().to_vec())
        })
        .collect::<StoreResult<Vec<_>>>()?;
    for key in keys {
        index.remove(key.as_slice())?;
    }
    Ok(())
}
