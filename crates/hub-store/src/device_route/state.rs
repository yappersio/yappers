use redb::ReadableTable;

use super::{
    DeviceRouteStoreError, MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT, MAX_DEVICE_ROUTE_BYTES_TOTAL,
    MAX_DEVICE_ROUTES_PER_ACCOUNT, MAX_DEVICE_ROUTES_TOTAL, MAX_VALUE_BYTES, TableUsage,
    decode_record, selector_from_key,
};

pub(super) const CONTROL_KEY: &[u8] = b"\xffhub.device-route-table-state.v1";
const STATE_VERSION: u16 = 1;
const STATE_DOMAIN: &str = "hub.device-route-table-state.v1";
const STATE_HEADER_BYTES: usize = 2 + 8 + 8 + 8 + 32;
const CATALOG_ENTRY_BYTES: usize = 68 + 4 + 32;
const MAX_STATE_BYTES: usize = STATE_HEADER_BYTES + MAX_DEVICE_ROUTES_TOTAL * CATALOG_ENTRY_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CatalogRow {
    key: Vec<u8>,
    value_len: u32,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeviceRouteTableState {
    revision: u64,
    rows: Vec<CatalogRow>,
    bytes: u64,
    commitment: [u8; 32],
}

impl DeviceRouteTableState {
    fn new(
        rows: Vec<CatalogRow>,
        bytes: u64,
        revision: u64,
    ) -> Result<Self, DeviceRouteStoreError> {
        if revision == 0 || rows.len() > MAX_DEVICE_ROUTES_TOTAL {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route table state is invalid",
            ));
        }
        if rows
            .iter()
            .any(|row| usize::try_from(row.value_len).is_ok_and(|len| len > MAX_VALUE_BYTES))
            || rows.windows(2).any(|pair| pair[0].key >= pair[1].key)
        {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route table catalog is not canonical",
            ));
        }
        let derived_bytes = rows.iter().try_fold(0_u64, |total, row| {
            total
                .checked_add(u64::from(row.value_len))
                .ok_or(DeviceRouteStoreError::GlobalByteQuotaExceeded)
        })?;
        if derived_bytes != bytes {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route table byte total is invalid",
            ));
        }
        let commitment = state_commitment(revision, &rows, bytes)?;
        Ok(Self {
            revision,
            rows,
            bytes,
            commitment,
        })
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) const fn fingerprint(&self) -> [u8; 32] {
        self.commitment
    }

    fn with_replaced(
        &self,
        key: Vec<u8>,
        proposed: Option<&[u8]>,
    ) -> Result<Self, DeviceRouteStoreError> {
        let mut rows = self.rows.clone();
        match rows.binary_search_by(|row| row.key.cmp(&key)) {
            Ok(index) => match proposed {
                Some(value) => {
                    let value_len = u32::try_from(value.len())
                        .map_err(|_| DeviceRouteStoreError::GlobalByteQuotaExceeded)?;
                    let digest = *blake3::hash(value).as_bytes();
                    if rows[index].value_len == value_len && rows[index].digest == digest {
                        return Ok(self.clone());
                    }
                    rows[index] = CatalogRow {
                        key,
                        value_len,
                        digest,
                    };
                }
                None => {
                    rows.remove(index);
                }
            },
            Err(index) => {
                let Some(value) = proposed else {
                    return Ok(self.clone());
                };
                rows.insert(
                    index,
                    CatalogRow {
                        key,
                        value_len: u32::try_from(value.len())
                            .map_err(|_| DeviceRouteStoreError::GlobalByteQuotaExceeded)?,
                        digest: *blake3::hash(value).as_bytes(),
                    },
                );
            }
        }
        let bytes = rows.iter().try_fold(0_u64, |total, row| {
            total
                .checked_add(u64::from(row.value_len))
                .ok_or(DeviceRouteStoreError::GlobalByteQuotaExceeded)
        })?;
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(DeviceRouteStoreError::GlobalRowQuotaExceeded)?;
        Self::new(rows, bytes, revision)
    }
}

pub(crate) fn initialize_in_database(
    database: &redb::Database,
) -> Result<(), DeviceRouteStoreError> {
    let mut write = database.begin_write().map_err(crate::StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(crate::StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    initialize_in_write(&write)?;
    write.commit().map_err(crate::StoreError::from)?;
    Ok(())
}

/// Repair of the open and deferred checks: drops the route rows that do not decode and writes
/// the control row again from the rows left. A dropped route is fetched again from its peer.
pub(crate) fn repair_in_database(database: &redb::Database) -> Result<(), DeviceRouteStoreError> {
    let mut write = database.begin_write().map_err(crate::StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(crate::StoreError::from)?;
    write.set_two_phase_commit(true);
    {
        let mut table = write
            .open_table(crate::schema::DEVICE_ROUTES)
            .map_err(crate::StoreError::from)?;
        let revision = read_state(&table).map_or(0, |state| state.revision());
        let mut unreadable = Vec::new();
        for entry in table.iter().map_err(crate::StoreError::from)? {
            let (key, value) = entry.map_err(crate::StoreError::from)?;
            if key.value() == CONTROL_KEY {
                continue;
            }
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
        let revision = revision
            .checked_add(1)
            .ok_or(DeviceRouteStoreError::GlobalRowQuotaExceeded)?;
        let derived = derive_state(&table, revision)?;
        let encoded = encode_state(&derived)?;
        table
            .insert(CONTROL_KEY, encoded.as_slice())
            .map_err(crate::StoreError::from)?;
    }
    write.commit().map_err(crate::StoreError::from)?;
    Ok(())
}

fn initialize_in_write(write: &redb::WriteTransaction) -> Result<(), DeviceRouteStoreError> {
    let mut table = write
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    let stored = table
        .get(CONTROL_KEY)
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec());
    match stored {
        Some(raw) => {
            let stored = decode_state(&raw)?;
            if stored == derive_state(&table, stored.revision())? {
                Ok(())
            } else {
                Err(DeviceRouteStoreError::Corrupt(
                    "device route table state disagrees with rows",
                ))
            }
        }
        None => {
            let has_data_rows = {
                let mut rows = table.iter().map_err(crate::StoreError::from)?;
                rows.next()
                    .transpose()
                    .map_err(crate::StoreError::from)?
                    .is_some()
            };
            if has_data_rows {
                return Err(DeviceRouteStoreError::Corrupt(
                    "device route table has data without control state",
                ));
            }
            let derived = derive_state(&table, 1)?;
            let encoded = encode_state(&derived)?;
            table
                .insert(CONTROL_KEY, encoded.as_slice())
                .map_err(crate::StoreError::from)?;
            Ok(())
        }
    }
}

pub(super) fn audit_table<T>(
    table: &T,
) -> Result<(DeviceRouteTableState, TableUsage), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let raw = table
        .get(CONTROL_KEY)
        .map_err(crate::StoreError::from)?
        .ok_or(DeviceRouteStoreError::Corrupt(
            "device route table control row is missing",
        ))?;
    let stored = decode_state(raw.value())?;
    let derived = derive_state(table, stored.revision())?;
    if stored != derived {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table state disagrees with rows",
        ));
    }
    let usage = derive_usage(table)?;
    if usage.rows != stored.rows.len()
        || usage.bytes
            != usize::try_from(stored.bytes)
                .map_err(|_| DeviceRouteStoreError::GlobalByteQuotaExceeded)?
    {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table usage disagrees with rows",
        ));
    }
    Ok((stored, usage))
}

/// The stored table state and the usage its catalog records, read from the control row alone:
/// no route row is decoded, so one bad row of another account never fails a write.
pub(super) fn state_and_usage<T>(
    table: &T,
) -> Result<(DeviceRouteTableState, TableUsage), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let state = read_state(table)?;
    let mut usage = TableUsage::default();
    for row in &state.rows {
        let selector = selector_from_key(&row.key)?;
        let bytes = row.value_len as usize;
        usage.rows += 1;
        usage.bytes += bytes;
        let account = usage.accounts.entry(selector.account_id).or_default();
        account.rows += 1;
        account.bytes += bytes;
    }
    Ok((state, usage))
}

pub(super) fn write_state(
    table: &mut redb::Table<&[u8], &[u8]>,
    expected: &DeviceRouteTableState,
    proposed: &DeviceRouteTableState,
) -> Result<(), DeviceRouteStoreError> {
    let actual = table
        .get(CONTROL_KEY)
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec());
    if actual.as_deref() != Some(encode_state(expected)?.as_slice()) {
        return Err(DeviceRouteStoreError::RouteChanged);
    }
    let encoded = encode_state(proposed)?;
    table
        .insert(CONTROL_KEY, encoded.as_slice())
        .map_err(crate::StoreError::from)?;
    Ok(())
}

pub(super) fn enforce_state<T>(
    table: &T,
    expected: &DeviceRouteTableState,
) -> Result<(), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let actual = table
        .get(CONTROL_KEY)
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec());
    if actual.as_deref() != Some(encode_state(expected)?.as_slice()) {
        return Err(DeviceRouteStoreError::RouteChanged);
    }
    Ok(())
}

pub(super) fn read_state<T>(table: &T) -> Result<DeviceRouteTableState, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let raw = table
        .get(CONTROL_KEY)
        .map_err(crate::StoreError::from)?
        .ok_or(DeviceRouteStoreError::Corrupt(
            "device route table control row is missing",
        ))?;
    decode_state(raw.value())
}

/// Test seam: the same rows under the next revision, as any other writer's
/// commit leaves the table's state.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn state_after_foreign_commit(
    state: &DeviceRouteTableState,
) -> Result<DeviceRouteTableState, DeviceRouteStoreError> {
    let revision = state
        .revision
        .checked_add(1)
        .ok_or(DeviceRouteStoreError::GlobalRowQuotaExceeded)?;
    DeviceRouteTableState::new(state.rows.clone(), state.bytes, revision)
}

pub(super) fn state_after_row_change(
    state: &DeviceRouteTableState,
    key: &[u8],
    proposed: Option<&[u8]>,
) -> Result<DeviceRouteTableState, DeviceRouteStoreError> {
    state.with_replaced(key.to_vec(), proposed)
}

fn derive_state<T>(table: &T, revision: u64) -> Result<DeviceRouteTableState, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut rows = Vec::new();
    let mut bytes = 0_u64;
    for entry in table.iter().map_err(crate::StoreError::from)? {
        let (key, value) = entry.map_err(crate::StoreError::from)?;
        if key.value() == CONTROL_KEY {
            continue;
        }
        let selector = selector_from_key(key.value())?;
        decode_record(value.value(), selector)?;
        if value.value().len() > MAX_VALUE_BYTES {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route value exceeds bound",
            ));
        }
        bytes = bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| DeviceRouteStoreError::GlobalByteQuotaExceeded)?,
            )
            .ok_or(DeviceRouteStoreError::GlobalByteQuotaExceeded)?;
        rows.push(CatalogRow {
            key: key.value().to_vec(),
            value_len: u32::try_from(value.value().len())
                .map_err(|_| DeviceRouteStoreError::GlobalByteQuotaExceeded)?,
            digest: *blake3::hash(value.value()).as_bytes(),
        });
    }
    rows.sort_by(|left, right| left.key.cmp(&right.key));
    if rows.windows(2).any(|pair| pair[0].key >= pair[1].key) {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table catalog is not canonical",
        ));
    }
    DeviceRouteTableState::new(rows, bytes, revision)
}

fn derive_usage<T>(table: &T) -> Result<TableUsage, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut usage = TableUsage::default();
    for entry in table.iter().map_err(crate::StoreError::from)? {
        let (key, value) = entry.map_err(crate::StoreError::from)?;
        if key.value() == CONTROL_KEY {
            continue;
        }
        usage.rows = usage
            .rows
            .checked_add(1)
            .ok_or(DeviceRouteStoreError::GlobalRowQuotaExceeded)?;
        if usage.rows > MAX_DEVICE_ROUTES_TOTAL {
            return Err(DeviceRouteStoreError::GlobalRowQuotaExceeded);
        }
        let selector = selector_from_key(key.value())?;
        decode_record(value.value(), selector)?;
        let value_bytes = value.value().len();
        usage.bytes = usage
            .bytes
            .checked_add(value_bytes)
            .ok_or(DeviceRouteStoreError::GlobalByteQuotaExceeded)?;
        if usage.bytes > MAX_DEVICE_ROUTE_BYTES_TOTAL {
            return Err(DeviceRouteStoreError::GlobalByteQuotaExceeded);
        }
        let account = usage.accounts.entry(selector.account_id).or_default();
        account.rows = account
            .rows
            .checked_add(1)
            .ok_or(DeviceRouteStoreError::AccountRowQuotaExceeded)?;
        account.bytes = account
            .bytes
            .checked_add(value_bytes)
            .ok_or(DeviceRouteStoreError::AccountByteQuotaExceeded)?;
        if account.rows > MAX_DEVICE_ROUTES_PER_ACCOUNT {
            return Err(DeviceRouteStoreError::AccountRowQuotaExceeded);
        }
        if account.bytes > MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT {
            return Err(DeviceRouteStoreError::AccountByteQuotaExceeded);
        }
    }
    Ok(usage)
}

fn state_commitment(
    revision: u64,
    rows: &[CatalogRow],
    bytes: u64,
) -> Result<[u8; 32], DeviceRouteStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(STATE_DOMAIN);
    hasher.update(&STATE_VERSION.to_be_bytes());
    hasher.update(&revision.to_be_bytes());
    hasher.update(
        &u64::try_from(rows.len())
            .map_err(|_| DeviceRouteStoreError::GlobalRowQuotaExceeded)?
            .to_be_bytes(),
    );
    hasher.update(&bytes.to_be_bytes());
    for row in rows {
        hasher.update(&row.key);
        hasher.update(&row.value_len.to_be_bytes());
        hasher.update(&row.digest);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn encode_state(state: &DeviceRouteTableState) -> Result<Vec<u8>, DeviceRouteStoreError> {
    let mut bytes = Vec::with_capacity(STATE_HEADER_BYTES + state.rows.len() * CATALOG_ENTRY_BYTES);
    bytes.extend_from_slice(&STATE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&state.revision.to_be_bytes());
    bytes.extend_from_slice(
        &u64::try_from(state.rows.len())
            .map_err(|_| DeviceRouteStoreError::GlobalRowQuotaExceeded)?
            .to_be_bytes(),
    );
    bytes.extend_from_slice(&state.bytes.to_be_bytes());
    bytes.extend_from_slice(&state.commitment);
    for row in &state.rows {
        bytes.extend_from_slice(&row.key);
        bytes.extend_from_slice(&row.value_len.to_be_bytes());
        bytes.extend_from_slice(&row.digest);
    }
    Ok(bytes)
}

fn decode_state(bytes: &[u8]) -> Result<DeviceRouteTableState, DeviceRouteStoreError> {
    if bytes.len() < STATE_HEADER_BYTES || bytes.len() > MAX_STATE_BYTES {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table state length is invalid",
        ));
    }
    let version = u16::from_be_bytes(
        bytes[..2]
            .try_into()
            .map_err(|_| DeviceRouteStoreError::Corrupt("device route state is truncated"))?,
    );
    if version != STATE_VERSION {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table state version is unsupported",
        ));
    }
    let revision = u64::from_be_bytes(bytes[2..10].try_into().map_err(|_| {
        DeviceRouteStoreError::Corrupt("device route table state revision is invalid")
    })?);
    let count = usize::try_from(u64::from_be_bytes(bytes[10..18].try_into().map_err(
        |_| DeviceRouteStoreError::Corrupt("device route table state count is invalid"),
    )?))
    .map_err(|_| DeviceRouteStoreError::Corrupt("device route table state count is invalid"))?;
    if count > MAX_DEVICE_ROUTES_TOTAL
        || bytes.len() != STATE_HEADER_BYTES + count * CATALOG_ENTRY_BYTES
    {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table state catalog length is invalid",
        ));
    }
    let total = u64::from_be_bytes(bytes[18..26].try_into().map_err(|_| {
        DeviceRouteStoreError::Corrupt("device route table state bytes are invalid")
    })?);
    let commitment: [u8; 32] = bytes[26..58]
        .try_into()
        .map_err(|_| DeviceRouteStoreError::Corrupt("device route table commitment is invalid"))?;
    let mut rows = Vec::with_capacity(count);
    let mut cursor = STATE_HEADER_BYTES;
    for _ in 0..count {
        let key = bytes[cursor..cursor + 68].to_vec();
        cursor += 68;
        selector_from_key(&key)?;
        let value_len = u32::from_be_bytes(
            bytes[cursor..cursor + 4]
                .try_into()
                .expect("checked state row length"),
        );
        cursor += 4;
        let digest: [u8; 32] = bytes[cursor..cursor + 32]
            .try_into()
            .expect("checked state row digest");
        cursor += 32;
        rows.push(CatalogRow {
            key,
            value_len,
            digest,
        });
    }
    let decoded = DeviceRouteTableState::new(rows, total, revision)?;
    if decoded.commitment != commitment {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route table commitment is invalid",
        ));
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: u8, value: u8) -> CatalogRow {
        CatalogRow {
            key: vec![key; 68],
            value_len: 6,
            digest: [value; 32],
        }
    }

    #[test]
    fn fingerprint_binds_revision() {
        let first = DeviceRouteTableState::new(vec![row(1, 2)], 6, 1).unwrap();
        let second = DeviceRouteTableState::new(vec![row(1, 2)], 6, 2).unwrap();
        assert_ne!(first.fingerprint(), second.fingerprint());
    }

    #[test]
    fn semantic_noop_preserves_revision() {
        let first = DeviceRouteTableState::new(Vec::new(), 0, 3).unwrap();
        let second = first.with_replaced(vec![1; 68], Some(&[2; 6])).unwrap();
        let same = second.with_replaced(vec![1; 68], Some(&[2; 6])).unwrap();
        assert_eq!(same, second);
    }

    #[test]
    fn bootstrap_rejects_data_without_control_state() {
        let directory = tempfile::tempdir().unwrap();
        let database = redb::Database::create(directory.path().join("routes.redb")).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(crate::schema::DEVICE_ROUTES).unwrap();
            let key = [1_u8; 68];
            let value = [2_u8];
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
        write.commit().unwrap();

        assert!(matches!(
            initialize_in_database(&database),
            Err(DeviceRouteStoreError::Corrupt(
                "device route table has data without control state"
            ))
        ));
    }
}
