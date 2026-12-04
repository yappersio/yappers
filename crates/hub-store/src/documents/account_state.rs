use hub_core::ids::AccountId;
use redb::{ReadableTable, ReadableTableMetadata};

use crate::schema;

use super::{
    DocumentStoreError, MAX_DOCUMENTS_PER_ACCOUNT, MAX_DOCUMENTS_TOTAL, decode_document_key,
};

const STATE_VERSION: u16 = 1;
const STATE_BYTES: usize = 2 + AccountId::BYTE_LEN + 8 + 8 + 8;
/// bound: history-pending:retired-peers -- L11/A3: counts retired relationship documents, which
/// stay for life. Pending (L11): deleting a retired pair's document once its RETIRE is folded
/// into the account's retired-incarnation set.
const MAX_STATE_ROWS: usize = MAX_DOCUMENTS_TOTAL;
/// bound: object -- the size of one item; nothing accumulates.
pub(super) const MAX_DOCUMENT_VALUE_BYTES: usize =
    super::MAX_DOCUMENT_BYTES + (super::MAX_DOCUMENT_HEADS * 32) + 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DocumentAccountState {
    account_id: AccountId,
    revision: u64,
    record_count: u64,
    stored_bytes: u64,
}

impl DocumentAccountState {
    fn empty(account_id: AccountId) -> Self {
        Self {
            account_id,
            revision: 0,
            record_count: 0,
            stored_bytes: 0,
        }
    }
}

pub(super) fn upsert_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
    next: &[u8],
    peer_account: Option<AccountId>,
) -> Result<(), DocumentStoreError> {
    validate_record_shape(account_id, key, next)?;
    let previous = {
        let mut documents = write.open_table(schema::DOCUMENTS)?;
        let previous = documents.get(key)?.map(|value| value.value().to_vec());
        documents.insert(key, next)?;
        previous
    };
    {
        // A relationship document keeps no index entry; an account document always has one.
        let mut index = write.open_table(schema::DOCUMENT_ACCOUNT_INDEX)?;
        if is_account_document(account_id, peer_account) {
            index.insert(key, b"".as_slice())?;
        } else {
            index.remove(key)?;
        }
    }
    apply_change(write, account_id, previous.as_deref(), Some(next))?;
    touch_document_in_write(write, account_id, peer_account)?;
    Ok(())
}

pub(super) fn remove_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    key: &[u8],
    peer_account: Option<AccountId>,
) -> Result<bool, DocumentStoreError> {
    let previous = {
        let mut documents = write.open_table(schema::DOCUMENTS)?;
        let previous = documents.get(key)?.map(|value| value.value().to_vec());
        if previous.is_some() {
            documents.remove(key)?;
        }
        previous
    };
    let Some(previous) = previous else {
        return Ok(false);
    };
    validate_record_shape(account_id, key, &previous)?;
    write
        .open_table(schema::DOCUMENT_ACCOUNT_INDEX)?
        .remove(key)?;
    apply_change(write, account_id, Some(&previous), None)?;
    touch_document_in_write(write, account_id, peer_account)?;
    Ok(true)
}

#[cfg(test)]
pub(crate) fn raw_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<Vec<u8>>, DocumentStoreError> {
    read.open_table(schema::DOCUMENT_ACCOUNT_STATE)?
        .get(account_id.as_bytes().as_slice())?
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
type DecodedAccountState = (u64, u64, u64);

#[cfg(test)]
pub(super) fn decoded_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<DecodedAccountState>, DocumentStoreError> {
    raw_in_read(read, account_id)?
        .as_deref()
        .map(|encoded| {
            let state = decode_state(account_id, encoded)?;
            Ok((state.revision, state.record_count, state.stored_bytes))
        })
        .transpose()
}

/// A relationship document is one peer's evidence; every other document is the account's own.
fn is_account_document(account_id: AccountId, peer_account: Option<AccountId>) -> bool {
    peer_account.is_none_or(|peer| peer == account_id)
}

/// A relationship document is one peer's evidence; every other document is the account's own.
fn touch_document_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: Option<AccountId>,
) -> Result<(), DocumentStoreError> {
    match peer_account {
        Some(peer) if peer != account_id => {
            crate::account_evidence::touch_peer_in_write(write, account_id, peer)?;
        }
        _ => crate::account_evidence::touch_account_in_write(write, account_id)?,
    }
    Ok(())
}

fn apply_change(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    previous: Option<&[u8]>,
    next: Option<&[u8]>,
) -> Result<(), DocumentStoreError> {
    let mut states = write.open_table(schema::DOCUMENT_ACCOUNT_STATE)?;
    let current = states
        .get(account_id.as_bytes().as_slice())?
        .map(|value| decode_state(account_id, value.value()))
        .transpose()?
        .unwrap_or_else(|| DocumentAccountState::empty(account_id));
    if current.revision == 0 && previous.is_some() {
        return Err(DocumentStoreError::Corrupt(
            "document row exists without account state",
        ));
    }
    if current.revision == 0 && states.len()? >= MAX_STATE_ROWS as u64 {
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
    }
    states.insert(
        account_id.as_bytes().as_slice(),
        encode_state(proposed).as_slice(),
    )?;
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

fn encode_state(state: DocumentAccountState) -> [u8; STATE_BYTES] {
    let mut encoded = [0_u8; STATE_BYTES];
    encoded[..2].copy_from_slice(&STATE_VERSION.to_be_bytes());
    encoded[2..34].copy_from_slice(state.account_id.as_bytes());
    encoded[34..42].copy_from_slice(&state.revision.to_be_bytes());
    encoded[42..50].copy_from_slice(&state.record_count.to_be_bytes());
    encoded[50..].copy_from_slice(&state.stored_bytes.to_be_bytes());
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
        stored_bytes: u64::from_be_bytes(encoded[50..].try_into().expect("stored bytes")),
    })
}

#[cfg(test)]
mod tests {}
