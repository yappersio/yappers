use redb::ReadableTable;

use super::{
    DeviceRouteStoreError, MAX_DEVICE_ROUTES_PER_ACCOUNT, MAX_DEVICE_ROUTES_TOTAL, MAX_VALUE_BYTES,
    TableUsage, decode_record, selector_from_key,
};

/// The table's row and byte totals and each account's, read from the key and value lengths
/// alone: no route row is decoded, so one bad row never fails another account's write.
pub(super) fn usage<T>(table: &T) -> Result<TableUsage, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut usage = TableUsage::default();
    for entry in table.iter().map_err(crate::StoreError::from)? {
        let (key, value) = entry.map_err(crate::StoreError::from)?;
        let bytes = value.value().len();
        usage.rows += 1;
        usage.bytes += bytes;
        if let Ok(selector) = selector_from_key(key.value()) {
            let account = usage.accounts.entry(selector.account_id).or_default();
            account.rows += 1;
            account.bytes += bytes;
        }
    }
    Ok(usage)
}

/// Every row decodes and the table holds its quotas: the deferred check.
pub(super) fn audit_table<T>(table: &T) -> Result<(), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    for entry in table.iter().map_err(crate::StoreError::from)? {
        let (key, value) = entry.map_err(crate::StoreError::from)?;
        if value.value().len() > MAX_VALUE_BYTES {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route value exceeds bound",
            ));
        }
        decode_record(value.value(), selector_from_key(key.value())?)?;
    }
    let usage = usage(table)?;
    if usage.rows > MAX_DEVICE_ROUTES_TOTAL
        || usage
            .accounts
            .values()
            .any(|account| account.rows > MAX_DEVICE_ROUTES_PER_ACCOUNT)
    {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table exceeds its quota",
        ));
    }
    Ok(())
}

/// Repair of the deferred check: drops the route rows that do not decode. A dropped route is
/// fetched again from its peer.
pub(crate) fn repair_in_database(database: &redb::Database) -> Result<(), DeviceRouteStoreError> {
    let write = crate::durable_write(database)?;
    {
        let mut table = write
            .open_table(crate::schema::DEVICE_ROUTES)
            .map_err(crate::StoreError::from)?;
        let mut unreadable = Vec::new();
        for entry in table.iter().map_err(crate::StoreError::from)? {
            let (key, value) = entry.map_err(crate::StoreError::from)?;
            let readable = value.value().len() <= MAX_VALUE_BYTES
                && selector_from_key(key.value())
                    .and_then(|selector| decode_record(value.value(), selector))
                    .is_ok();
            if !readable {
                unreadable.push(key.value().to_vec());
            }
        }
        for key in unreadable {
            table
                .remove(key.as_slice())
                .map_err(crate::StoreError::from)?;
        }
    }
    write.commit().map_err(crate::StoreError::from)?;
    Ok(())
}
