use std::collections::BTreeMap;

use hub_core::ids::AccountId;
use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    DOCUMENT_KEY_BYTES, DocumentStoreError, MAX_DOCUMENTS_PER_ACCOUNT, MAX_DOCUMENTS_TOTAL,
    decode_document_key,
};

const STATE_VERSION: u16 = 1;
const STATE_BYTES: usize = 2 + AccountId::BYTE_LEN + 8 + 8 + 8 + 32;
const MAX_STATE_ROWS: usize = MAX_DOCUMENTS_TOTAL;
pub(super) const MAX_DOCUMENT_VALUE_BYTES: usize =
    super::MAX_DOCUMENT_BYTES + (super::MAX_DOCUMENT_HEADS * 32) + 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DocumentAccountState {
    account_id: AccountId,
    revision: u64,
    record_count: u64,
    stored_bytes: u64,
    commitment: [u8; 32],
}

impl DocumentAccountState {
    fn empty(account_id: AccountId) -> Self {
        Self {
            account_id,
            revision: 0,
            record_count: 0,
            stored_bytes: 0,
            commitment: [0; 32],
        }
    }
}

pub(super) fn upsert_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
    next: &[u8],
) -> Result<(), DocumentStoreError> {
    validate_record_shape(account_id, key, next)?;
    let previous = {
        let mut documents = write
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let previous = documents
            .get(key)
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        documents.insert(key, next).map_err(StoreError::from)?;
        previous
    };
    apply_change(write, account_id, key, previous.as_deref(), Some(next))?;
    // Every document of the account is account-view evidence.
    crate::account_evidence::touch_in_write(write, account_id)?;
    Ok(())
}

pub(super) fn remove_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
) -> Result<bool, DocumentStoreError> {
    let removed = remove_retired_in_write(write, account_id, key)?;
    if removed {
        crate::account_evidence::touch_in_write(write, account_id)?;
    }
    Ok(removed)
}

/// [`remove_in_write`] for an activity document below the activity-retention floor, which the
/// account-view evidence already leaves out: its removal leaves the view current.
pub(super) fn remove_retired_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
) -> Result<bool, DocumentStoreError> {
    let previous = {
        let mut documents = write
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let previous = documents
            .get(key)
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        if previous.is_some() {
            documents.remove(key).map_err(StoreError::from)?;
        }
        previous
    };
    let Some(previous) = previous else {
        return Ok(false);
    };
    validate_record_shape(account_id, key, &previous)?;
    apply_change(write, account_id, key, Some(&previous), None)?;
    Ok(true)
}

#[cfg(test)]
pub(crate) fn raw_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<Vec<u8>>, DocumentStoreError> {
    read.open_table(schema::DOCUMENT_ACCOUNT_STATE)
        .map_err(StoreError::from)?
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            if value.value().len() != STATE_BYTES {
                return Err(DocumentStoreError::Corrupt(
                    "document account state size is invalid",
                ));
            }
            decode_state(account_id, value.value())?;
            Ok(value.value().to_vec())
        })
        .transpose()
}

#[cfg(test)]
type DecodedAccountState = (u64, u64, u64, [u8; 32]);

#[cfg(test)]
pub(super) fn decoded_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<DecodedAccountState>, DocumentStoreError> {
    raw_in_read(read, account_id)?
        .as_deref()
        .map(|encoded| {
            let state = decode_state(account_id, encoded)?;
            Ok((
                state.revision,
                state.record_count,
                state.stored_bytes,
                state.commitment,
            ))
        })
        .transpose()
}

pub(super) fn audit(
    read: &redb::ReadTransaction,
    documents: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(), StoreError> {
    let states = read.open_table(schema::DOCUMENT_ACCOUNT_STATE)?;
    if states.len()? > MAX_STATE_ROWS as u64 {
        return Err(StoreError::Corrupt(
            "document account state count exceeds bound",
        ));
    }

    let mut expected = BTreeMap::<AccountId, DocumentAccountState>::new();
    for entry in documents.iter()? {
        let (key, value) = entry?;
        if key.value().len() != DOCUMENT_KEY_BYTES {
            return Err(StoreError::Corrupt("document key length is invalid"));
        }
        if value.value().len() > MAX_DOCUMENT_VALUE_BYTES {
            return Err(StoreError::Corrupt("document value exceeds audit bound"));
        }
        let (account_id, _) = decode_document_key(key.value())
            .map_err(|_| StoreError::Corrupt("document account state key is invalid"))?;
        let state = expected
            .entry(account_id)
            .or_insert_with(|| DocumentAccountState::empty(account_id));
        state.record_count = state
            .record_count
            .checked_add(1)
            .filter(|count| *count <= MAX_DOCUMENTS_PER_ACCOUNT as u64)
            .ok_or(StoreError::Corrupt(
                "document account state record count exceeds bound",
            ))?;
        state.stored_bytes = state
            .stored_bytes
            .checked_add(value.value().len() as u64)
            .ok_or(StoreError::Corrupt(
                "document account state byte count overflow",
            ))?;
        xor_commitment(
            &mut state.commitment,
            record_commitment(key.value(), value.value()),
        );
    }

    let mut seen = BTreeMap::<AccountId, ()>::new();
    for entry in states.iter()? {
        let (key, value) = entry?;
        if key.value().len() != AccountId::BYTE_LEN || value.value().len() != STATE_BYTES {
            return Err(StoreError::Corrupt(
                "document account state row shape is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(
            key.value()
                .try_into()
                .expect("checked document account state key"),
        );
        let persisted = decode_state(account_id, value.value())
            .map_err(|_| StoreError::Corrupt("document account state is invalid"))?;
        if persisted.revision == 0
            || persisted.record_count > MAX_DOCUMENTS_PER_ACCOUNT as u64
            || seen.insert(account_id, ()).is_some()
        {
            return Err(StoreError::Corrupt(
                "document account state metadata is invalid",
            ));
        }
        let computed = expected
            .remove(&account_id)
            .unwrap_or_else(|| DocumentAccountState::empty(account_id));
        if persisted.record_count != computed.record_count
            || persisted.stored_bytes != computed.stored_bytes
            || persisted.commitment != computed.commitment
        {
            return Err(StoreError::Corrupt(
                "document account state mismatches document rows",
            ));
        }
    }
    if !expected.is_empty() {
        return Err(StoreError::Corrupt(
            "document rows are missing account state",
        ));
    }
    Ok(())
}

fn apply_change(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
    previous: Option<&[u8]>,
    next: Option<&[u8]>,
) -> Result<(), DocumentStoreError> {
    let mut states = write
        .open_table(schema::DOCUMENT_ACCOUNT_STATE)
        .map_err(StoreError::from)?;
    let current = states
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_state(account_id, value.value()))
        .transpose()?
        .unwrap_or_else(|| DocumentAccountState::empty(account_id));
    if current.revision == 0 && previous.is_some() {
        return Err(DocumentStoreError::Corrupt(
            "document row exists without account state",
        ));
    }
    if current.revision == 0 && states.len().map_err(StoreError::from)? >= MAX_STATE_ROWS as u64 {
        return Err(DocumentStoreError::TotalDocumentQuotaExceeded);
    }

    let mut proposed = current;
    proposed.revision = proposed
        .revision
        .checked_add(1)
        .ok_or(DocumentStoreError::RevisionExhausted)?;
    if let Some(previous) = previous {
        proposed.record_count =
            proposed
                .record_count
                .checked_sub(1)
                .ok_or(DocumentStoreError::Corrupt(
                    "document account state record count underflow",
                ))?;
        proposed.stored_bytes = proposed
            .stored_bytes
            .checked_sub(previous.len() as u64)
            .ok_or(DocumentStoreError::Corrupt(
                "document account state byte count underflow",
            ))?;
        xor_commitment(&mut proposed.commitment, record_commitment(key, previous));
    }
    if let Some(next) = next {
        proposed.record_count = proposed
            .record_count
            .checked_add(1)
            .filter(|count| *count <= MAX_DOCUMENTS_PER_ACCOUNT as u64)
            .ok_or(DocumentStoreError::AccountDocumentQuotaExceeded)?;
        proposed.stored_bytes = proposed.stored_bytes.checked_add(next.len() as u64).ok_or(
            DocumentStoreError::Corrupt("document account state byte count overflow"),
        )?;
        xor_commitment(&mut proposed.commitment, record_commitment(key, next));
    }
    states
        .insert(
            account_id.as_bytes().as_slice(),
            encode_state(proposed).as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

fn validate_record_shape(
    account_id: AccountId,
    key: &[u8],
    value: &[u8],
) -> Result<(), DocumentStoreError> {
    let (key_account, _) = decode_document_key(key)?;
    if key_account != account_id {
        return Err(DocumentStoreError::Corrupt(
            "document account state key scope mismatch",
        ));
    }
    if value.len() > MAX_DOCUMENT_VALUE_BYTES {
        return Err(DocumentStoreError::DocumentTooLarge);
    }
    Ok(())
}

fn record_commitment(key: &[u8], value: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.document-account-record.v1");
    hasher.update(&(key.len() as u64).to_be_bytes());
    hasher.update(key);
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(value);
    *hasher.finalize().as_bytes()
}

fn xor_commitment(target: &mut [u8; 32], value: [u8; 32]) {
    for (target, value) in target.iter_mut().zip(value) {
        *target ^= value;
    }
}

fn encode_state(state: DocumentAccountState) -> [u8; STATE_BYTES] {
    let mut encoded = [0_u8; STATE_BYTES];
    encoded[..2].copy_from_slice(&STATE_VERSION.to_be_bytes());
    encoded[2..34].copy_from_slice(state.account_id.as_bytes());
    encoded[34..42].copy_from_slice(&state.revision.to_be_bytes());
    encoded[42..50].copy_from_slice(&state.record_count.to_be_bytes());
    encoded[50..58].copy_from_slice(&state.stored_bytes.to_be_bytes());
    encoded[58..].copy_from_slice(&state.commitment);
    encoded
}

fn decode_state(
    expected_account: AccountId,
    encoded: &[u8],
) -> Result<DocumentAccountState, DocumentStoreError> {
    if encoded.len() != STATE_BYTES
        || u16::from_be_bytes(encoded[..2].try_into().expect("state version")) != STATE_VERSION
    {
        return Err(DocumentStoreError::Corrupt(
            "document account state encoding is invalid",
        ));
    }
    let account_id = AccountId::from_bytes(encoded[2..34].try_into().expect("account id"));
    if account_id != expected_account {
        return Err(DocumentStoreError::Corrupt(
            "document account state account mismatch",
        ));
    }
    Ok(DocumentAccountState {
        account_id,
        revision: u64::from_be_bytes(encoded[34..42].try_into().expect("revision")),
        record_count: u64::from_be_bytes(encoded[42..50].try_into().expect("record count")),
        stored_bytes: u64::from_be_bytes(encoded[50..58].try_into().expect("stored bytes")),
        commitment: encoded[58..].try_into().expect("commitment"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentDescriptor, Store};
    use hub_core::{
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        wire::{DocumentKind, WireVersion},
    };

    fn seeded(marker: u8) -> (tempfile::TempDir, Store, AccountId, DocumentDescriptor) {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([marker; 32]);
        let descriptor = DocumentDescriptor::new(
            account,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
                document_kind: DocumentKind::NOTE,
                partition: 1,
                generation: 1,
            },
        )
        .unwrap();
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], b"state")
            .unwrap();
        (temp, store, account, descriptor)
    }

    fn assert_state_mutation_rejected(marker: u8, mutate: fn(&mut [u8])) {
        let (temp, store, account, _) = seeded(marker);
        let write = store.database().begin_write().unwrap();
        let mut states = write.open_table(schema::DOCUMENT_ACCOUNT_STATE).unwrap();
        let mut encoded = states
            .get(account.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        mutate(&mut encoded);
        states
            .insert(account.as_bytes().as_slice(), encoded.as_slice())
            .unwrap();
        drop(states);
        write.commit().unwrap();
        drop(store);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn startup_rejects_missing_document_account_state() {
        let (temp, store, account, _) = seeded(31);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::DOCUMENT_ACCOUNT_STATE)
            .unwrap()
            .remove(account.as_bytes().as_slice())
            .unwrap();
        write.commit().unwrap();
        drop(store);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn startup_rejects_orphan_document_account_state() {
        let (temp, store, account, descriptor) = seeded(32);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::DOCUMENTS)
            .unwrap()
            .remove(super::super::document_key(account, descriptor.document_id).as_slice())
            .unwrap();
        write.commit().unwrap();
        drop(store);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn startup_rejects_mismatched_document_account_state_fields() {
        fn zero_revision(encoded: &mut [u8]) {
            encoded[34..42].fill(0);
        }
        fn increment_count(encoded: &mut [u8]) {
            let count = u64::from_be_bytes(encoded[42..50].try_into().unwrap());
            encoded[42..50].copy_from_slice(&count.checked_add(1).unwrap().to_be_bytes());
        }
        fn increment_bytes(encoded: &mut [u8]) {
            let bytes = u64::from_be_bytes(encoded[50..58].try_into().unwrap());
            encoded[50..58].copy_from_slice(&bytes.checked_add(1).unwrap().to_be_bytes());
        }
        fn flip_commitment(encoded: &mut [u8]) {
            encoded[58] ^= 1;
        }

        for (marker, mutate) in [
            (33, zero_revision as fn(&mut [u8])),
            (34, increment_count),
            (35, increment_bytes),
            (36, flip_commitment),
        ] {
            assert_state_mutation_rejected(marker, mutate);
        }
    }
}
