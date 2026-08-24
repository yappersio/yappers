use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, StoreResult, schema};

use super::InboxStoreError;

const USAGE_KEY: &[u8] = b"global";
const USAGE_VERSION: u16 = 1;
const USAGE_ENCODED_BYTES: usize = 2 + 8 + 8 + 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReplayUsage {
    pub(crate) sender_rows: u64,
    pub(crate) binding_rows: u64,
    pub(crate) total_bytes: u64,
}

pub(crate) fn initialize_or_repair_usage_in_write(
    write: &redb::WriteTransaction,
) -> StoreResult<()> {
    let usage = derive_usage_in_write(write)?;
    clear_usage_rows_in_write(write)?;
    store_usage_in_write(write, usage).map_err(|error| match error {
        InboxStoreError::Store(error) => error,
        _ => StoreError::Corrupt("replay usage initialization failed"),
    })
}

fn clear_usage_rows_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    let mut table = write.open_table(schema::REPLAY_USAGE)?;
    let keys = table
        .iter()?
        .map(|entry| {
            let (key, _) = entry?;
            Ok(key.value().to_vec())
        })
        .collect::<StoreResult<Vec<_>>>()?;
    for key in keys {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

pub(crate) fn load_usage_in_write(
    write: &redb::WriteTransaction,
) -> Result<ReplayUsage, InboxStoreError> {
    let table = write
        .open_table(schema::REPLAY_USAGE)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != 1 {
        return Err(InboxStoreError::Corrupt(
            "replay usage row count is invalid",
        ));
    }
    let value = table
        .get(USAGE_KEY)
        .map_err(StoreError::from)?
        .ok_or(InboxStoreError::Corrupt("replay usage row is missing"))?;
    decode_usage(value.value())
}

pub(crate) fn load_usage_in_read(read: &redb::ReadTransaction) -> StoreResult<ReplayUsage> {
    let table = read.open_table(schema::REPLAY_USAGE)?;
    if table.len()? != 1 {
        return Err(StoreError::Corrupt("replay usage row count is invalid"));
    }
    let value = table
        .get(USAGE_KEY)?
        .ok_or(StoreError::Corrupt("replay usage row is missing"))?;
    decode_usage(value.value()).map_err(|_| StoreError::Corrupt("replay usage row is invalid"))
}

pub(crate) fn store_usage_in_write(
    write: &redb::WriteTransaction,
    usage: ReplayUsage,
) -> Result<(), InboxStoreError> {
    let encoded = encode_usage(usage);
    write
        .open_table(schema::REPLAY_USAGE)
        .map_err(StoreError::from)?
        .insert(USAGE_KEY, encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

fn derive_usage_in_write(write: &redb::WriteTransaction) -> StoreResult<ReplayUsage> {
    let mut usage = ReplayUsage::default();
    let states = write.open_table(schema::REPLAY)?;
    for entry in states.iter()? {
        let (_, value) = entry?;
        usage.sender_rows = usage
            .sender_rows
            .checked_add(1)
            .ok_or(StoreError::Corrupt("replay sender usage count overflow"))?;
        usage.total_bytes = checked_add_bytes(usage.total_bytes, value.value().len())?;
    }
    let bindings = write.open_table(schema::REPLAY_BINDINGS)?;
    for entry in bindings.iter()? {
        let (_, value) = entry?;
        usage.binding_rows = usage
            .binding_rows
            .checked_add(1)
            .ok_or(StoreError::Corrupt("replay binding usage count overflow"))?;
        usage.total_bytes = checked_add_bytes(usage.total_bytes, value.value().len())?;
    }
    Ok(usage)
}

fn checked_add_bytes(total: u64, value_len: usize) -> StoreResult<u64> {
    let value_len = u64::try_from(value_len)
        .map_err(|_| StoreError::Corrupt("replay value length does not fit usage counter"))?;
    total
        .checked_add(value_len)
        .ok_or(StoreError::Corrupt("replay byte usage count overflow"))
}

fn encode_usage(usage: ReplayUsage) -> [u8; USAGE_ENCODED_BYTES] {
    let mut encoded = [0_u8; USAGE_ENCODED_BYTES];
    encoded[..2].copy_from_slice(&USAGE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&usage.sender_rows.to_be_bytes());
    encoded[10..18].copy_from_slice(&usage.binding_rows.to_be_bytes());
    encoded[18..].copy_from_slice(&usage.total_bytes.to_be_bytes());
    encoded
}

fn decode_usage(encoded: &[u8]) -> Result<ReplayUsage, InboxStoreError> {
    if encoded.len() != USAGE_ENCODED_BYTES {
        return Err(InboxStoreError::Corrupt(
            "replay usage row length is invalid",
        ));
    }
    let version = u16::from_be_bytes(
        encoded[..2]
            .try_into()
            .expect("replay usage version slice is fixed"),
    );
    if version != USAGE_VERSION {
        return Err(InboxStoreError::Corrupt(
            "replay usage row version is invalid",
        ));
    }
    Ok(ReplayUsage {
        sender_rows: u64::from_be_bytes(
            encoded[2..10]
                .try_into()
                .expect("replay usage sender-row slice is fixed"),
        ),
        binding_rows: u64::from_be_bytes(
            encoded[10..18]
                .try_into()
                .expect("replay usage binding-row slice is fixed"),
        ),
        total_bytes: u64::from_be_bytes(
            encoded[18..]
                .try_into()
                .expect("replay usage byte slice is fixed"),
        ),
    })
}
