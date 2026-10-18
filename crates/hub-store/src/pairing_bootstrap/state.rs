use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL, MAX_PAIRING_BOOTSTRAPS_TOTAL, PairingBootstrapStoreError,
    value::MAX_PAIRING_BOOTSTRAP_VALUE_BYTES,
};

const STATE_VERSION: u16 = 1;
const STATE_KEY: &[u8] = b"global";
const STATE_HEADER_BYTES: usize = 2 + 8 + 8 + 8 + 32 + 4;
const STATE_ENTRY_BYTES: usize = AccountId::BYTE_LEN + 8 + 32;
const MAX_STATE_BYTES: usize =
    STATE_HEADER_BYTES + MAX_PAIRING_BOOTSTRAPS_TOTAL * STATE_ENTRY_BYTES;
const STATE_COMMITMENT_DOMAIN: &str = "hub.pairing-bootstrap-state.v1";
const PREPARED_DIGEST_DOMAIN: &str = "hub.prepared-pairing-bootstrap-mutation.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
struct StateEntry {
    account_id: AccountId,
    bytes: u64,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BootstrapState {
    revision: u64,
    count: u64,
    bytes: u64,
    commitment: [u8; 32],
    entries: Vec<StateEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedBootstrapMutation {
    account_id: AccountId,
    expected_row: Option<Vec<u8>>,
    proposed_row: Option<Vec<u8>>,
    expected_state: Vec<u8>,
    proposed_state: Vec<u8>,
    digest: [u8; 32],
    _seal: Seal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seal;

pub(crate) struct CheckedBootstrapMutation<'prepared, 'write> {
    prepared: &'prepared PreparedBootstrapMutation,
    write: &'write redb::WriteTransaction,
}

impl PreparedBootstrapMutation {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn proposed_row(&self) -> Option<&[u8]> {
        self.proposed_row.as_deref()
    }
}

pub(crate) fn initialize_in_write(
    write: &redb::WriteTransaction,
    fresh: bool,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::PAIRING_BOOTSTRAP_STATE)?;
    if fresh {
        let zero = encode_state(&BootstrapState::empty())
            .map_err(|_| StoreError::Corrupt("pairing bootstrap state initialization failed"))?;
        table.insert(STATE_KEY, zero.as_slice())?;
    }
    Ok(())
}

pub(crate) fn prepare_mutation_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    proposed_row: Option<Vec<u8>>,
) -> Result<PreparedBootstrapMutation, PairingBootstrapStoreError> {
    if proposed_row
        .as_ref()
        .is_some_and(|row| row.len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES)
    {
        return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
    }
    let expected_row = bounded_row_in_read(read, account_id)?;
    let expected_state = bounded_state_in_read(read)?;
    let mut state = decode_state(&expected_state)?;
    require_row_parity(&state, account_id, expected_row.as_deref())?;
    update_state_entry(&mut state, account_id, proposed_row.as_deref())?;
    let proposed_state = encode_state(&state)?;
    let mut prepared = PreparedBootstrapMutation {
        account_id,
        expected_row,
        proposed_row,
        expected_state,
        proposed_state,
        digest: [0; 32],
        _seal: Seal,
    };
    prepared.digest = derive_prepared_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn check_prepared_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedBootstrapMutation,
) -> Result<CheckedBootstrapMutation<'prepared, 'write>, PairingBootstrapStoreError> {
    if derive_prepared_digest(prepared) != prepared.digest
        || prepared
            .expected_row
            .as_ref()
            .is_some_and(|row| row.len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES)
        || prepared
            .proposed_row
            .as_ref()
            .is_some_and(|row| row.len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES)
        || prepared.expected_state.len() > MAX_STATE_BYTES
        || prepared.proposed_state.len() > MAX_STATE_BYTES
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "prepared pairing bootstrap mutation is invalid",
        ));
    }
    let table = write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    let current = table
        .get(prepared.account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if !raw_matches(
        current.as_ref().map(|value| value.value()),
        prepared.expected_row.as_deref(),
    ) {
        return Err(PairingBootstrapStoreError::PreparedStateChanged);
    }
    drop(current);
    drop(table);

    let state = write
        .open_table(schema::PAIRING_BOOTSTRAP_STATE)
        .map_err(StoreError::from)?;
    if state.len().map_err(StoreError::from)? != 1 {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state row is missing",
        ));
    }
    let current = state.get(STATE_KEY).map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if !raw_matches(
        current.as_ref().map(|value| value.value()),
        Some(prepared.expected_state.as_slice()),
    ) {
        return Err(PairingBootstrapStoreError::PreparedStateChanged);
    }
    Ok(CheckedBootstrapMutation { prepared, write })
}

pub(crate) fn apply_checked_in_write(
    checked: CheckedBootstrapMutation<'_, '_>,
) -> Result<(), PairingBootstrapStoreError> {
    let prepared = checked.prepared;
    {
        let mut table = checked
            .write
            .open_table(schema::PAIRING_BOOTSTRAPS)
            .map_err(StoreError::from)?;
        match prepared.proposed_row.as_deref() {
            Some(row) => {
                table
                    .insert(prepared.account_id.as_bytes().as_slice(), row)
                    .map_err(StoreError::from)?;
            }
            None => {
                table
                    .remove(prepared.account_id.as_bytes().as_slice())
                    .map_err(StoreError::from)?;
            }
        }
    }
    checked
        .write
        .open_table(schema::PAIRING_BOOTSTRAP_STATE)
        .map_err(StoreError::from)?
        .insert(STATE_KEY, prepared.proposed_state.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

/// Repair of the open check: writes the summary row again from the bootstrap rows (it only
/// derives from them); the rows themselves, signed install evidence, are never touched.
pub(crate) fn rebuild(store: &crate::Store) -> Result<(), StoreError> {
    let corrupt = |_| StoreError::Corrupt("pairing bootstrap state rebuild failed");
    let write = store.begin_durable_write()?;
    {
        let rows = write.open_table(schema::PAIRING_BOOTSTRAPS)?;
        let mut state = BootstrapState::empty();
        if let Ok(previous) = bounded_state_in_write(&write)
            .map_err(drop)
            .and_then(|raw| decode_state(&raw).map_err(drop))
        {
            state.revision = previous.revision;
        }
        for entry in rows.iter()? {
            let (key, value) = entry?;
            let Ok(account) = <[u8; AccountId::BYTE_LEN]>::try_from(key.value()) else {
                continue;
            };
            update_state_entry(
                &mut state,
                AccountId::from_bytes(account),
                Some(value.value()),
            )
            .map_err(corrupt)?;
        }
        state.revision = state.revision.saturating_add(1).max(1);
        let encoded = encode_state(&state).map_err(corrupt)?;
        write
            .open_table(schema::PAIRING_BOOTSTRAP_STATE)?
            .insert(STATE_KEY, encoded.as_slice())?;
    }
    store.commit_durable(write)
}

fn bounded_state_in_write(write: &redb::WriteTransaction) -> Result<Vec<u8>, StoreError> {
    write
        .open_table(schema::PAIRING_BOOTSTRAP_STATE)?
        .get(STATE_KEY)?
        .map(|value| value.value().to_vec())
        .ok_or(StoreError::Corrupt("pairing bootstrap state is missing"))
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::PAIRING_BOOTSTRAPS)?;
    if table.len()? > MAX_PAIRING_BOOTSTRAPS_TOTAL as u64 {
        return Err(StoreError::Corrupt(
            "pairing bootstrap row quota is exceeded",
        ));
    }
    let mut entries = Vec::new();
    let mut total_bytes = 0_u64;
    for entry in table.iter()? {
        let (key, value) = entry?;
        let account_bytes: [u8; AccountId::BYTE_LEN] = key
            .value()
            .try_into()
            .map_err(|_| StoreError::Corrupt("pairing bootstrap key is invalid"))?;
        if value.value().len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES {
            return Err(StoreError::Corrupt(
                "pairing bootstrap value exceeds canonical bound",
            ));
        }
        let bytes = value.value().len() as u64;
        total_bytes = total_bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL as u64)
            .ok_or(StoreError::Corrupt(
                "pairing bootstrap byte quota is exceeded",
            ))?;
        entries.push(StateEntry {
            account_id: AccountId::from_bytes(account_bytes),
            bytes,
            digest: *blake3::hash(value.value()).as_bytes(),
        });
    }
    entries.sort_by_key(|entry| entry.account_id);
    if entries
        .windows(2)
        .any(|pair| pair[0].account_id >= pair[1].account_id)
    {
        return Err(StoreError::Corrupt(
            "pairing bootstrap state has duplicate accounts",
        ));
    }
    let encoded = bounded_state_in_read(&read)
        .map_err(|_| StoreError::Corrupt("pairing bootstrap state audit failed"))?;
    let state = decode_state(&encoded)
        .map_err(|_| StoreError::Corrupt("pairing bootstrap state audit failed"))?;
    if state.entries != entries
        || state.count != entries.len() as u64
        || state.bytes != total_bytes
        || state.commitment != derive_commitment(&entries)
    {
        return Err(StoreError::Corrupt(
            "pairing bootstrap state mismatches rows",
        ));
    }
    Ok(())
}

impl BootstrapState {
    fn empty() -> Self {
        Self {
            revision: 0,
            count: 0,
            bytes: 0,
            commitment: derive_commitment(&[]),
            entries: Vec::new(),
        }
    }
}

fn update_state_entry(
    state: &mut BootstrapState,
    account_id: AccountId,
    proposed_row: Option<&[u8]>,
) -> Result<(), PairingBootstrapStoreError> {
    let index = state
        .entries
        .binary_search_by_key(&account_id, |entry| entry.account_id);
    let current = index.ok().map(|index| &state.entries[index]);
    let proposed = proposed_row.map(|row| StateEntry {
        account_id,
        bytes: row.len() as u64,
        digest: *blake3::hash(row).as_bytes(),
    });
    if current == proposed.as_ref() {
        return Ok(());
    }
    match (index, proposed) {
        (Ok(index), Some(entry)) => state.entries[index] = entry,
        (Ok(index), None) => {
            state.entries.remove(index);
        }
        (Err(index), Some(entry)) => state.entries.insert(index, entry),
        (Err(_), None) => {}
    }
    state.revision = state
        .revision
        .checked_add(1)
        .filter(|revision| *revision != 0)
        .ok_or(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state revision exhausted",
        ))?;
    state.count = state.entries.len() as u64;
    state.bytes = state.entries.iter().try_fold(0_u64, |total, entry| {
        total
            .checked_add(entry.bytes)
            .filter(|bytes| *bytes <= MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL as u64)
            .ok_or(PairingBootstrapStoreError::InstallQuotaExceeded)
    })?;
    if state.entries.len() > MAX_PAIRING_BOOTSTRAPS_TOTAL {
        return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
    }
    state.commitment = derive_commitment(&state.entries);
    Ok(())
}

fn require_row_parity(
    state: &BootstrapState,
    account_id: AccountId,
    row: Option<&[u8]>,
) -> Result<(), PairingBootstrapStoreError> {
    let entry = state
        .entries
        .binary_search_by_key(&account_id, |entry| entry.account_id)
        .ok()
        .map(|index| &state.entries[index]);
    let matches = match (entry, row) {
        (None, None) => true,
        (Some(entry), Some(row)) => {
            entry.bytes == row.len() as u64
                && entry.digest.as_slice() == blake3::hash(row).as_bytes()
        }
        _ => false,
    };
    if !matches {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state entry mismatches row",
        ));
    }
    Ok(())
}

fn encode_state(state: &BootstrapState) -> Result<Vec<u8>, PairingBootstrapStoreError> {
    validate_state(state)?;
    let mut encoded =
        Vec::with_capacity(STATE_HEADER_BYTES + state.entries.len() * STATE_ENTRY_BYTES);
    encoded.extend_from_slice(&STATE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&state.revision.to_be_bytes());
    encoded.extend_from_slice(&state.count.to_be_bytes());
    encoded.extend_from_slice(&state.bytes.to_be_bytes());
    encoded.extend_from_slice(&state.commitment);
    encoded.extend_from_slice(&(state.entries.len() as u32).to_be_bytes());
    for entry in &state.entries {
        encoded.extend_from_slice(entry.account_id.as_bytes());
        encoded.extend_from_slice(&entry.bytes.to_be_bytes());
        encoded.extend_from_slice(&entry.digest);
    }
    Ok(encoded)
}

fn decode_state(encoded: &[u8]) -> Result<BootstrapState, PairingBootstrapStoreError> {
    if encoded.len() < STATE_HEADER_BYTES || encoded.len() > MAX_STATE_BYTES {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state length is invalid",
        ));
    }
    if u16::from_be_bytes(encoded[0..2].try_into().expect("state version")) != STATE_VERSION {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state version is unsupported",
        ));
    }
    let entry_count =
        u32::from_be_bytes(encoded[58..62].try_into().expect("state entry count")) as usize;
    if entry_count > MAX_PAIRING_BOOTSTRAPS_TOTAL
        || STATE_HEADER_BYTES + entry_count * STATE_ENTRY_BYTES != encoded.len()
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state layout is invalid",
        ));
    }
    let mut entries = Vec::with_capacity(entry_count);
    for entry in encoded[STATE_HEADER_BYTES..].chunks_exact(STATE_ENTRY_BYTES) {
        entries.push(StateEntry {
            account_id: AccountId::from_bytes(entry[..32].try_into().expect("state account")),
            bytes: u64::from_be_bytes(entry[32..40].try_into().expect("state bytes")),
            digest: entry[40..72].try_into().expect("state digest"),
        });
    }
    let state = BootstrapState {
        revision: u64::from_be_bytes(encoded[2..10].try_into().expect("state revision")),
        count: u64::from_be_bytes(encoded[10..18].try_into().expect("state count")),
        bytes: u64::from_be_bytes(encoded[18..26].try_into().expect("state bytes")),
        commitment: encoded[26..58].try_into().expect("state commitment"),
        entries,
    };
    validate_state(&state)?;
    if encode_state(&state)? != encoded {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state is not canonical",
        ));
    }
    Ok(state)
}

fn validate_state(state: &BootstrapState) -> Result<(), PairingBootstrapStoreError> {
    if state.entries.len() > MAX_PAIRING_BOOTSTRAPS_TOTAL
        || state.count != state.entries.len() as u64
        || state.revision < state.count
        || state
            .entries
            .windows(2)
            .any(|pair| pair[0].account_id >= pair[1].account_id)
        || state.revision == 0 && !state.entries.is_empty()
        || state.bytes
            != state
                .entries
                .iter()
                .try_fold(0_u64, |total, entry| total.checked_add(entry.bytes))
                .ok_or(PairingBootstrapStoreError::Corrupt(
                    "pairing bootstrap state byte count overflowed",
                ))?
        || state.bytes > MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL as u64
        || state.commitment != derive_commitment(&state.entries)
        || state
            .entries
            .iter()
            .any(|entry| entry.bytes == 0 || entry.bytes > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES as u64)
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state is invalid",
        ));
    }
    Ok(())
}

fn derive_commitment(entries: &[StateEntry]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(STATE_COMMITMENT_DOMAIN);
    hasher.update(&(entries.len() as u64).to_be_bytes());
    for entry in entries {
        hasher.update(entry.account_id.as_bytes());
        hasher.update(&entry.bytes.to_be_bytes());
        hasher.update(&entry.digest);
    }
    *hasher.finalize().as_bytes()
}

fn derive_prepared_digest(prepared: &PreparedBootstrapMutation) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DIGEST_DOMAIN);
    hasher.update(prepared.account_id.as_bytes());
    hash_optional(&mut hasher, prepared.expected_row.as_deref());
    hash_optional(&mut hasher, prepared.proposed_row.as_deref());
    hash_bytes(&mut hasher, &prepared.expected_state);
    hash_bytes(&mut hasher, &prepared.proposed_state);
    *hasher.finalize().as_bytes()
}

fn hash_optional(hasher: &mut blake3::Hasher, value: Option<&[u8]>) {
    match value {
        Some(value) => {
            hasher.update(&[1]);
            hash_bytes(hasher, value);
        }
        None => {
            hasher.update(&[0]);
        }
    }
}

fn hash_bytes(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(blake3::hash(value).as_bytes());
}

fn bounded_row_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<Vec<u8>>, PairingBootstrapStoreError> {
    let table = read
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    let value = table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    value
        .map(|value| {
            if value.value().len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES {
                return Err(PairingBootstrapStoreError::Corrupt(
                    "pairing bootstrap value exceeds canonical bound",
                ));
            }
            Ok(value.value().to_vec())
        })
        .transpose()
}

fn bounded_state_in_read(
    read: &redb::ReadTransaction,
) -> Result<Vec<u8>, PairingBootstrapStoreError> {
    let table = read
        .open_table(schema::PAIRING_BOOTSTRAP_STATE)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != 1 {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state row is missing",
        ));
    }
    bounded_state_value(table.get(STATE_KEY).map_err(StoreError::from)?)
}

fn bounded_state_value(
    value: Option<redb::AccessGuard<'_, &[u8]>>,
) -> Result<Vec<u8>, PairingBootstrapStoreError> {
    let value = value.ok_or(PairingBootstrapStoreError::Corrupt(
        "pairing bootstrap state row is missing",
    ))?;
    if value.value().len() > MAX_STATE_BYTES {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap state exceeds canonical bound",
        ));
    }
    Ok(value.value().to_vec())
}

fn raw_matches(actual: Option<&[u8]>, expected: Option<&[u8]>) -> bool {
    match (actual, expected) {
        (None, None) => true,
        (Some(actual), Some(expected)) => actual == expected,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    #[test]
    fn state_round_trip_binds_sorted_catalog_and_usage() {
        let mut state = BootstrapState::empty();
        update_state_entry(&mut state, AccountId::from_bytes([2; 32]), Some(b"second")).unwrap();
        update_state_entry(&mut state, AccountId::from_bytes([1; 32]), Some(b"first")).unwrap();
        let encoded = encode_state(&state).unwrap();
        assert_eq!(decode_state(&encoded).unwrap(), state);
        assert_eq!(state.count, 2);
        assert_eq!(state.bytes, 11);
        assert_eq!(state.entries[0].account_id, AccountId::from_bytes([1; 32]));
    }

    #[test]
    fn state_rejects_missing_orphan_and_quota_metadata() {
        let mut state = BootstrapState::empty();
        update_state_entry(&mut state, AccountId::from_bytes([3; 32]), Some(b"row")).unwrap();
        let mut orphan = state.clone();
        orphan.count = 0;
        assert!(validate_state(&orphan).is_err());
        let mut oversized = state.clone();
        oversized.bytes = MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL as u64 + 1;
        assert!(validate_state(&oversized).is_err());
        assert!(require_row_parity(&state, AccountId::from_bytes([4; 32]), Some(b"row")).is_err());
    }

    #[test]
    fn exact_replay_keeps_revision_stable() {
        let account_id = AccountId::from_bytes([5; 32]);
        let mut state = BootstrapState::empty();
        update_state_entry(&mut state, account_id, Some(b"row")).unwrap();
        let revision = state.revision;
        update_state_entry(&mut state, account_id, Some(b"row")).unwrap();
        assert_eq!(state.revision, revision);
        update_state_entry(&mut state, account_id, Some(b"replacement")).unwrap();
        assert_eq!(state.revision, revision + 1);
        update_state_entry(&mut state, account_id, None).unwrap();
        assert_eq!(state.revision, revision + 2);
        assert_eq!(state.count, 0);
        assert_eq!(decode_state(&encode_state(&state).unwrap()).unwrap(), state);
    }

    #[test]
    fn durable_state_tracks_insert_replace_and_remove_revisions() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let account_id = AccountId::from_bytes([6; 32]);

        for proposed in [Some(b"first".to_vec()), Some(b"second".to_vec()), None] {
            let read = store.database().begin_read().expect("read");
            let prepared =
                prepare_mutation_in_read(&read, account_id, proposed).expect("prepare mutation");
            drop(read);
            let write = store.database().begin_write().expect("write");
            let checked = check_prepared_in_write(&write, &prepared).expect("check mutation");
            apply_checked_in_write(checked).expect("apply mutation");
            write.commit().expect("commit mutation");
        }

        let read = store.database().begin_read().expect("read state");
        let state = decode_state(&bounded_state_in_read(&read).expect("state bytes"))
            .expect("state decode");
        assert_eq!(state.revision, 3);
        assert_eq!(state.count, 0);
        assert_eq!(state.bytes, 0);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn global_state_cas_rejects_disjoint_account_race() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let first = AccountId::from_bytes([7; 32]);
        let second = AccountId::from_bytes([8; 32]);
        let read = store.database().begin_read().expect("read");
        let stale =
            prepare_mutation_in_read(&read, first, Some(b"first".to_vec())).expect("stale prepare");
        let winner =
            prepare_mutation_in_read(&read, second, Some(b"second".to_vec())).expect("winner");
        drop(read);

        let write = store.database().begin_write().expect("winner write");
        let checked = check_prepared_in_write(&write, &winner).expect("winner check");
        apply_checked_in_write(checked).expect("winner apply");
        write.commit().expect("winner commit");

        let write = store.database().begin_write().expect("stale write");
        assert!(matches!(
            check_prepared_in_write(&write, &stale),
            Err(PairingBootstrapStoreError::PreparedStateChanged)
        ));
    }

    #[test]
    fn mutation_rejects_row_over_quota_before_state_work() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        assert!(matches!(
            prepare_mutation_in_read(
                &read,
                AccountId::from_bytes([9; 32]),
                Some(vec![0; MAX_PAIRING_BOOTSTRAP_VALUE_BYTES + 1]),
            ),
            Err(PairingBootstrapStoreError::InstallQuotaExceeded)
        ));
    }
}
