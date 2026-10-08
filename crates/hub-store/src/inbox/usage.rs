use hub_core::limits::{PACKET_BODY_BYTES, RECEIPT_BODY_BYTES};
use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, StoreResult, schema};

use super::{
    InboxStoreError,
    codec::{DELIVERY_BINDING_BYTES, INBOX_HEADER_BYTES, RECEIPT_HEADER_BYTES},
    repository::{MAX_INBOX_BYTES, MAX_INBOX_PACKETS, PACKET_KEY_PREFIX},
};

const USAGE_KEY: &[u8] = b"global";
const USAGE_VERSION: u16 = 1;
const USAGE_ENCODED_BYTES: usize = 2 + 8 + 8;
pub(super) const RESERVED_TYPED_ROWS: u64 = 256;
const _: () = assert!(
    INBOX_HEADER_BYTES as u128
        + PACKET_BODY_BYTES as u128
        + RECEIPT_BODY_BYTES as u128
        + RECEIPT_HEADER_BYTES as u128
        + RECEIPT_BODY_BYTES as u128
        + DELIVERY_BINDING_BYTES as u128
        <= usize::MAX as u128
);
const RESERVED_TYPED_ROW_BYTES: usize = INBOX_HEADER_BYTES
    + PACKET_BODY_BYTES
    + RECEIPT_BODY_BYTES
    + RECEIPT_HEADER_BYTES
    + RECEIPT_BODY_BYTES
    + DELIVERY_BINDING_BYTES;
const _: () =
    assert!(RESERVED_TYPED_ROWS as u128 * RESERVED_TYPED_ROW_BYTES as u128 <= usize::MAX as u128);
const RESERVED_TYPED_BYTES_USIZE: usize = RESERVED_TYPED_ROWS as usize * RESERVED_TYPED_ROW_BYTES;
pub(super) const RESERVED_TYPED_BYTES: u64 = RESERVED_TYPED_BYTES_USIZE as u64;
pub(super) const OPAQUE_INBOX_PACKETS: u64 = MAX_INBOX_PACKETS
    .checked_sub(RESERVED_TYPED_ROWS)
    .expect("typed inbox row reservation fits global limit");
pub(super) const OPAQUE_INBOX_BYTES: u64 = MAX_INBOX_BYTES
    .checked_sub(RESERVED_TYPED_BYTES)
    .expect("typed inbox byte reservation fits global limit");

const _: () = assert!(RESERVED_TYPED_BYTES < MAX_INBOX_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxCapacityClass {
    Opaque,
    Typed,
}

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

pub(super) const fn admission_limits(capacity_class: InboxCapacityClass) -> (u64, u64) {
    match capacity_class {
        InboxCapacityClass::Opaque => (OPAQUE_INBOX_PACKETS, OPAQUE_INBOX_BYTES),
        InboxCapacityClass::Typed => (MAX_INBOX_PACKETS, MAX_INBOX_BYTES),
    }
}

#[cfg(test)]
thread_local! { static TEST_LIVE_BYTES: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) }; }
#[cfg(test)]
pub(super) struct TestLiveByteLimit(Option<u64>);
#[cfg(test)]
impl TestLiveByteLimit {
    pub(super) fn set(&self, bytes: u64) {
        TEST_LIVE_BYTES.set(Some(bytes));
    }
}
#[cfg(test)]
impl Drop for TestLiveByteLimit {
    fn drop(&mut self) {
        TEST_LIVE_BYTES.set(self.0);
    }
}
#[cfg(test)]
pub(super) fn test_live_byte_limit(bytes: u64) -> TestLiveByteLimit {
    TestLiveByteLimit(TEST_LIVE_BYTES.replace(Some(bytes)))
}

pub(super) fn enforce_usage_limits(
    usage: InboxUsage,
    capacity_class: InboxCapacityClass,
) -> Result<(), InboxStoreError> {
    let (packet_limit, byte_limit) = admission_limits(capacity_class);
    #[cfg(test)]
    let byte_limit = TEST_LIVE_BYTES.get().unwrap_or(byte_limit);
    if usage.packet_rows > packet_limit {
        return Err(InboxStoreError::CountQuotaExceeded);
    }
    if usage.total_bytes > byte_limit {
        return Err(InboxStoreError::ByteQuotaExceeded);
    }
    Ok(())
}

fn derive_usage_in_write(write: &redb::WriteTransaction) -> StoreResult<InboxUsage> {
    let inbox = write.open_table(schema::INBOX)?;
    let mut usage = InboxUsage::zero();
    let start = [PACKET_KEY_PREFIX];
    let mut end = [0xff; 33];
    end[0] = PACKET_KEY_PREFIX;
    let range: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) = (
        std::ops::Bound::Included(start.as_slice()),
        std::ops::Bound::Included(end.as_slice()),
    );
    for entry in inbox.range::<&[u8]>(range)? {
        let (_, value) = entry?;
        usage.total_bytes = checked_add_bytes(usage.total_bytes, value.value().len())?;
        usage.packet_rows = usage
            .packet_rows
            .checked_add(1)
            .ok_or(StoreError::Corrupt("inbox packet usage count overflow"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_reservation_arithmetic_matches_capacity_policy() {
        assert_eq!(
            RESERVED_TYPED_BYTES,
            RESERVED_TYPED_ROWS
                * (INBOX_HEADER_BYTES as u64
                    + PACKET_BODY_BYTES as u64
                    + RECEIPT_BODY_BYTES as u64
                    + RECEIPT_HEADER_BYTES as u64
                    + RECEIPT_BODY_BYTES as u64
                    + DELIVERY_BINDING_BYTES as u64)
        );
        assert_eq!(OPAQUE_INBOX_PACKETS, 10_000 - RESERVED_TYPED_ROWS);
        assert_eq!(OPAQUE_INBOX_BYTES, MAX_INBOX_BYTES - RESERVED_TYPED_BYTES);
        const _: () = assert!(RESERVED_TYPED_BYTES < MAX_INBOX_BYTES);
    }
}
