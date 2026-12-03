//! Bounded raw access and the existing sealed canonical codec at every row boundary.

use crate::transaction::WriteTransaction;
use crate::{Result, StoreError, schema::BytesTable};
use hub_core::codec::{
    CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body,
};
use redb::{ReadTransaction, ReadableTable};

/// bound: object -- the size of one item; nothing accumulates.
const MAX_RAW_BYTES: usize = 1_048_576;

pub(crate) trait ReadTables {
    fn read_bytes(&self, table: BytesTable, key: &[u8], max: usize) -> Result<Option<Vec<u8>>>;
    fn scan(
        &self,
        table: BytesTable,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        bytes: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>>;
}
macro_rules! reader {
    ($ty:ty) => {
        impl ReadTables for $ty {
            fn read_bytes(
                &self,
                definition: BytesTable,
                key: &[u8],
                max: usize,
            ) -> Result<Option<Vec<u8>>> {
                let table = self.open_table(definition)?;
                let value = table.get(key)?;
                value
                    .map(|value| {
                        if value.value().len() > max {
                            return Err(StoreError::Integrity);
                        }
                        Ok(value.value().to_vec())
                    })
                    .transpose()
            }
            fn scan(
                &self,
                definition: BytesTable,
                prefix: &[u8],
                after: Option<&[u8]>,
                limit: usize,
                bytes: usize,
            ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
                let table = self.open_table(definition)?;
                scan_table(&table, prefix, after, limit, bytes)
            }
        }
    };
}
reader!(ReadTransaction);

fn scan_table<T: ReadableTable<&'static [u8], &'static [u8]>>(
    table: &T,
    prefix: &[u8],
    after: Option<&[u8]>,
    limit: usize,
    budget: usize,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    validate_scan(prefix, after, limit, budget)?;
    let start = after.unwrap_or(prefix);
    let mut rows = Vec::new();
    let mut total = 0usize;
    for item in table.range(start..)? {
        let (key, value) = item?;
        let key = key.value();
        if !key.starts_with(prefix) {
            break;
        }
        if after.is_some_and(|after| key <= after) {
            continue;
        }
        let size = key
            .len()
            .checked_add(value.value().len())
            .ok_or(StoreError::Integrity)?;
        validate_disk_row(key, value.value())?;
        let next = total.checked_add(size).ok_or(StoreError::Integrity)?;
        if next > budget {
            if rows.is_empty() {
                return Err(StoreError::Integrity);
            }
            break;
        }
        rows.push((key.to_vec(), value.value().to_vec()));
        total = next;
        if rows.len() == limit {
            break;
        }
    }
    Ok(rows)
}

pub(crate) fn raw_get(
    tx: &impl ReadTables,
    table: BytesTable,
    key: &[u8],
) -> Result<Option<Vec<u8>>> {
    tx.read_bytes(table, key, MAX_RAW_BYTES)
}
pub(crate) fn get<T: CanonicalBody>(
    tx: &impl ReadTables,
    table: BytesTable,
    key: &[u8],
) -> Result<Option<T>> {
    tx.read_bytes(table, key, T::MAX_BODY_BYTES)?
        .map(|bytes| decode_canonical_body(&bytes).map_err(StoreError::from))
        .transpose()
}
pub(crate) fn raw_put(
    tx: &WriteTransaction,
    table: BytesTable,
    key: &[u8],
    bytes: &[u8],
) -> Result<()> {
    if bytes.len() > MAX_RAW_BYTES {
        return Err(StoreError::Integrity);
    }
    if key.len() > 256 {
        return Err(StoreError::Integrity);
    }
    tx.put(table, key, Some(bytes.to_vec()))?;
    Ok(())
}
pub(crate) fn put<T: CanonicalBody>(
    tx: &WriteTransaction,
    table: BytesTable,
    key: &[u8],
    value: &T,
) -> Result<()> {
    raw_put(tx, table, key, &encode_canonical_body(value)?)
}
pub(crate) fn remove(
    tx: &WriteTransaction,
    table: BytesTable,
    key: &[u8],
) -> Result<Option<Vec<u8>>> {
    let old = raw_get(tx, table, key)?;
    tx.put(table, key, None)?;
    Ok(old)
}

/// Removes a row without loading its previous value into the mutation budget.
pub(crate) fn delete(tx: &WriteTransaction, table: BytesTable, key: &[u8]) -> Result<()> {
    tx.put(table, key, None)
}
pub(crate) fn scan_prefix(
    tx: &impl ReadTables,
    table: BytesTable,
    prefix: &[u8],
    after: Option<&[u8]>,
    limit: usize,
    byte_budget: usize,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    tx.scan(table, prefix, after, limit, byte_budget)
}
pub(crate) fn u64_value(bytes: &[u8]) -> Result<u64> {
    bytes
        .try_into()
        .map(u64::from_be_bytes)
        .map_err(|_| StoreError::Integrity)
}
pub(crate) fn unknown(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::Canonical(CanonicalWireError::Unknown(_)) | StoreError::Unsupported
    )
}

pub(crate) fn validate_scan(
    prefix: &[u8],
    after: Option<&[u8]>,
    limit: usize,
    budget: usize,
) -> Result<()> {
    if limit == 0
        || limit > 100_000
        || budget == 0
        || budget > 64 * 1024 * 1024
        || after.is_some_and(|key| !key.starts_with(prefix))
    {
        return Err(StoreError::Malformed);
    }
    Ok(())
}
pub(crate) fn validate_disk_row(key: &[u8], value: &[u8]) -> Result<()> {
    if key.len() > 256 || value.len() > MAX_RAW_BYTES {
        return Err(StoreError::Integrity);
    }
    Ok(())
}
