//! Descriptor-only carried origins. Rows prove deterministic document identity,
//! never a signature, membership, checkpoint, or operation's acceptance.
use super::{
    DocumentStoreError, decode_document_key, decode_stored_document_metadata, document_key,
};
use crate::{StoreError, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::DocumentIdBody,
    ids::{AccountId, DocumentId},
    wire::DocumentKind,
};
use redb::{ReadableTable, ReadableTableMetadata};

// Temporary technical guard for explicit rotation preparation only. This is
// not an AL6 lifetime/reclaim contract; ordinary legacy writes never use it.
const MAX_ORIGIN_ROWS: usize = hub_viewbase::domain::MAX_DOCUMENT_DESCRIPTORS;
const MAX_ORIGIN_BYTES: usize = 512;

fn decode_origin(
    account: AccountId,
    id: DocumentId,
    bytes: &[u8],
) -> Result<DocumentIdBody, DocumentStoreError> {
    if bytes.len() > MAX_ORIGIN_BYTES {
        return Err(DocumentStoreError::Corrupt(
            "origin descriptor exceeds byte bound",
        ));
    }
    let body: DocumentIdBody = decode_canonical_body(bytes)
        .map_err(|_| DocumentStoreError::Corrupt("origin descriptor is not canonical"))?;
    let descriptor = hub_viewbase::AccountDocumentDescriptor::new(account, body.clone())
        .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    if descriptor.document_id != id
        || body.document_kind != DocumentKind::ACCOUNT_CORE
        || body.partition != 0
    {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    Ok(body)
}

/// Called only by explicit rotation preparation. Ordinary document upsert and
/// detach remain unchanged. A future gated producer must call this helper in its
/// atomic transaction while all original signed evidence is still pinned.
pub(super) fn retain_from_encoded_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    key: &[u8],
    encoded: &[u8],
) -> Result<(), DocumentStoreError> {
    let (key_account, id) = decode_document_key(key)?;
    if key_account != account {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    let metadata = decode_stored_document_metadata(account, id, encoded)?;
    let Some(body) = metadata.descriptor.account else {
        return Ok(());
    };
    if body.document_kind != DocumentKind::ACCOUNT_CORE {
        return Ok(());
    }
    let bytes = encode_canonical_body(&body).map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    decode_origin(account, id, &bytes)?;
    let mut origins = write
        .open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)
        .map_err(StoreError::from)?;
    if let Some(previous) = origins.get(key).map_err(StoreError::from)? {
        if decode_origin(account, id, previous.value())? != body {
            return Err(DocumentStoreError::InvalidDescriptor);
        }
        return Ok(());
    }
    if origins.len().map_err(StoreError::from)? >= MAX_ORIGIN_ROWS as u64 {
        return Err(DocumentStoreError::OriginDescriptorQuotaExceeded);
    }
    origins
        .insert(key, bytes.as_slice())
        .map_err(StoreError::from)?;
    drop(origins);
    crate::account_evidence::touch_in_write(write, account)?;
    Ok(())
}

pub(crate) fn snapshot_in_read(
    read: &redb::ReadTransaction,
    account: AccountId,
) -> Result<Vec<DocumentIdBody>, DocumentStoreError> {
    let table = read
        .open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? > MAX_ORIGIN_ROWS as u64 {
        return Err(DocumentStoreError::OriginDescriptorQuotaExceeded);
    }
    let start = document_key(account, DocumentId::from_bytes([0; 32]));
    let end = document_key(account, DocumentId::from_bytes([255; 32]));
    let mut bodies = Vec::new();
    for row in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        let (held_account, id) = decode_document_key(key.value())?;
        if held_account != account {
            return Err(DocumentStoreError::InvalidDescriptor);
        }
        bodies.push(decode_origin(account, id, value.value())?);
    }
    Ok(bodies)
}

pub(super) fn audit(read: &redb::ReadTransaction) -> Result<(), DocumentStoreError> {
    let table = read
        .open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? > MAX_ORIGIN_ROWS as u64 {
        return Err(DocumentStoreError::OriginDescriptorQuotaExceeded);
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (account, id) = decode_document_key(key.value())?;
        decode_origin(account, id, value.value())?;
    }
    Ok(())
}
