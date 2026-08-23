use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, StoreResult, schema};

use super::{InboxStoreError, repository::PACKET_KEY_PREFIX};

const USAGE_KEY: &[u8] = b"global";
const USAGE_VERSION: u16 = 1;
const USAGE_ENCODED_BYTES: usize = 2 + 8 + 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InboxUsage {
    pub(crate) packet_rows: u64,
    pub(crate) total_bytes: u64,
}

impl InboxUsage {
    const fn zero() -> Self {
        Self {
            packet_rows: 0,
            total_bytes: 0,
        }
    }
}

pub(crate) fn initialize_or_repair_usage_in_write(
    write: &redb::WriteTransaction,
    fresh: bool,
) -> StoreResult<()> {
    let usage = if fresh {
        InboxUsage::zero()
    } else {
        derive_usage_in_write(write)?
    };
    clear_usage_rows_in_write(write)?;
    store_usage_in_write(write, usage).map_err(|error| match error {
        InboxStoreError::Store(error) => error,
        _ => StoreError::Corrupt("inbox usage initialization failed"),
    })
}

fn clear_usage_rows_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    let mut table = write.open_table(schema::INBOX_USAGE)?;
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
) -> Result<InboxUsage, InboxStoreError> {
    let table = write
        .open_table(schema::INBOX_USAGE)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != 1 {
        return Err(InboxStoreError::Corrupt("inbox usage row count is invalid"));
    }
    let value = table
        .get(USAGE_KEY)
        .map_err(StoreError::from)?
        .ok_or(InboxStoreError::Corrupt("inbox usage row is missing"))?;
    decode_usage(value.value())
}

pub(crate) fn load_usage_in_read(read: &redb::ReadTransaction) -> StoreResult<InboxUsage> {
    let table = read.open_table(schema::INBOX_USAGE)?;
    if table.len()? != 1 {
        return Err(StoreError::Corrupt("inbox usage row count is invalid"));
    }
    let value = table
        .get(USAGE_KEY)?
        .ok_or(StoreError::Corrupt("inbox usage row is missing"))?;
    decode_usage(value.value()).map_err(|_| StoreError::Corrupt("inbox usage row is invalid"))
}

pub(crate) fn store_usage_in_write(
    write: &redb::WriteTransaction,
    usage: InboxUsage,
) -> Result<(), InboxStoreError> {
    let encoded = encode_usage(usage);
    write
        .open_table(schema::INBOX_USAGE)
        .map_err(StoreError::from)?
        .insert(USAGE_KEY, encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

pub(crate) fn apply_usage_delta(
    usage: InboxUsage,
    packet_rows_added: u64,
    packet_rows_removed: u64,
    total_bytes_added: u64,
    total_bytes_removed: u64,
) -> Result<InboxUsage, InboxStoreError> {
    let packet_rows = usage
        .packet_rows
        .checked_add(packet_rows_added)
        .and_then(|value| value.checked_sub(packet_rows_removed))
        .ok_or(InboxStoreError::Corrupt(
            "inbox packet usage delta overflow",
        ))?;
    let total_bytes = usage
        .total_bytes
        .checked_add(total_bytes_added)
        .and_then(|value| value.checked_sub(total_bytes_removed))
        .ok_or(InboxStoreError::Corrupt("inbox byte usage delta overflow"))?;
    Ok(InboxUsage {
        packet_rows,
        total_bytes,
    })
}

pub(crate) fn enforce_usage_limits(usage: InboxUsage) -> Result<(), InboxStoreError> {
    if usage.packet_rows > super::repository::MAX_INBOX_PACKETS {
        return Err(InboxStoreError::CountQuotaExceeded);
    }
    if usage.total_bytes > super::repository::MAX_INBOX_BYTES {
        return Err(InboxStoreError::ByteQuotaExceeded);
    }
    Ok(())
}

fn derive_usage_in_write(write: &redb::WriteTransaction) -> StoreResult<InboxUsage> {
    let inbox = write.open_table(schema::INBOX)?;
    let mut usage = InboxUsage::zero();
    for entry in inbox.iter()? {
        let (key, value) = entry?;
        usage.total_bytes = checked_add_bytes(usage.total_bytes, value.value().len())?;
        if key.value().first() == Some(&PACKET_KEY_PREFIX) {
            usage.packet_rows = usage
                .packet_rows
                .checked_add(1)
                .ok_or(StoreError::Corrupt("inbox packet usage count overflow"))?;
        }
    }

    let receipts = write.open_table(schema::INBOX_RECEIPTS)?;
    for entry in receipts.iter()? {
        let (_, value) = entry?;
        usage.total_bytes = checked_add_bytes(usage.total_bytes, value.value().len())?;
    }
    Ok(usage)
}

fn checked_add_bytes(total: u64, value_len: usize) -> StoreResult<u64> {
    let value_len = u64::try_from(value_len)
        .map_err(|_| StoreError::Corrupt("inbox value length does not fit usage counter"))?;
    total
        .checked_add(value_len)
        .ok_or(StoreError::Corrupt("inbox byte usage count overflow"))
}

fn encode_usage(usage: InboxUsage) -> [u8; USAGE_ENCODED_BYTES] {
    let mut encoded = [0_u8; USAGE_ENCODED_BYTES];
    encoded[..2].copy_from_slice(&USAGE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&usage.packet_rows.to_be_bytes());
    encoded[10..].copy_from_slice(&usage.total_bytes.to_be_bytes());
    encoded
}

fn decode_usage(encoded: &[u8]) -> Result<InboxUsage, InboxStoreError> {
    if encoded.len() != USAGE_ENCODED_BYTES {
        return Err(InboxStoreError::Corrupt(
            "inbox usage row length is invalid",
        ));
    }
    let version = u16::from_be_bytes(
        encoded[..2]
            .try_into()
            .expect("inbox usage version slice is fixed"),
    );
    if version != USAGE_VERSION {
        return Err(InboxStoreError::Corrupt(
            "inbox usage row version is invalid",
        ));
    }
    let packet_rows = u64::from_be_bytes(
        encoded[2..10]
            .try_into()
            .expect("inbox usage packet-row slice is fixed"),
    );
    let total_bytes = u64::from_be_bytes(
        encoded[10..]
            .try_into()
            .expect("inbox usage byte slice is fixed"),
    );
    Ok(InboxUsage {
        packet_rows,
        total_bytes,
    })
}
