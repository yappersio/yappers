//! Opaque document and rebuild-checkpoint persistence.
//!
//! Stored bytes carry no authority. Later phases must rebuild trusted state from
//! validated source and governance repositories.

use hub_core::ids::DocumentId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const DOCUMENT_HEADER_BYTES: usize = 2 + 8 + 4;
const CHECKPOINT_HEADER_BYTES: usize = 2 + 8 + 8 + 4;
pub const MAX_DOCUMENTS: u64 = hub_core::limits::SYNC_OFFER_DOCUMENTS as u64;
pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CHECKPOINT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSnapshot {
    pub document_id: DocumentId,
    pub revision: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSummary {
    pub document_id: DocumentId,
    pub revision: u64,
    pub byte_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointSnapshot {
    pub document_id: DocumentId,
    pub checkpoint_revision: u64,
    pub document_revision: u64,
    pub bytes: Vec<u8>,
}

pub struct DocumentRepository<'store> {
    store: &'store Store,
}

impl<'store> DocumentRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        document_id: DocumentId,
    ) -> Result<Option<DocumentSnapshot>, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let value = table
            .get(document_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        value
            .as_deref()
            .map(|value| decode_document(document_id, value))
            .transpose()
    }

    pub fn compare_and_replace(
        &self,
        document_id: DocumentId,
        expected_revision: Option<u64>,
        bytes: &[u8],
    ) -> Result<DocumentSnapshot, DocumentStoreError> {
        validate_bytes(
            bytes,
            MAX_DOCUMENT_BYTES,
            DocumentStoreError::DocumentTooLarge,
        )?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let next_revision;
        {
            let mut table = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let current = table
                .get(document_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current_revision = current
                .as_deref()
                .map(|value| decode_document(document_id, value).map(|snapshot| snapshot.revision))
                .transpose()?;
            if current_revision != expected_revision {
                return Err(DocumentStoreError::DocumentConflict {
                    expected: expected_revision,
                    actual: current_revision,
                });
            }
            if current_revision.is_none() && table.len().map_err(StoreError::from)? >= MAX_DOCUMENTS
            {
                return Err(DocumentStoreError::DocumentQuotaExceeded);
            }
            next_revision = current_revision
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(DocumentStoreError::RevisionExhausted)?;
            let encoded = encode_document(next_revision, bytes)?;
            table
                .insert(document_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(DocumentSnapshot {
            document_id,
            revision: next_revision,
            bytes: bytes.to_vec(),
        })
    }

    pub fn list(&self) -> Result<Vec<DocumentSummary>, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        if table.len().map_err(StoreError::from)? > MAX_DOCUMENTS {
            return Err(DocumentStoreError::Corrupt("document count exceeds quota"));
        }
        let mut documents = Vec::new();
        for entry in table.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let document_id = decode_document_key(key.value())?;
            let snapshot = decode_document(document_id, value.value())?;
            documents.push(DocumentSummary {
                document_id,
                revision: snapshot.revision,
                byte_len: snapshot.bytes.len(),
            });
        }
        Ok(documents)
    }

    pub fn checkpoint(
        &self,
        document_id: DocumentId,
    ) -> Result<Option<CheckpointSnapshot>, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::CHECKPOINTS)
            .map_err(StoreError::from)?;
        let value = table
            .get(document_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        value
            .as_deref()
            .map(|value| decode_checkpoint(document_id, value))
            .transpose()
    }

    pub fn replace_checkpoint(
        &self,
        document_id: DocumentId,
        expected_checkpoint_revision: Option<u64>,
        document_revision: u64,
        bytes: &[u8],
    ) -> Result<CheckpointSnapshot, DocumentStoreError> {
        validate_bytes(
            bytes,
            MAX_CHECKPOINT_BYTES,
            DocumentStoreError::CheckpointTooLarge,
        )?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let next_checkpoint_revision;
        {
            let documents = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let document = documents
                .get(document_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            let actual_document_revision = decode_document(document_id, &document)?.revision;
            if actual_document_revision != document_revision {
                return Err(DocumentStoreError::DocumentRevisionConflict {
                    expected: document_revision,
                    actual: actual_document_revision,
                });
            }
            let mut checkpoints = write
                .open_table(schema::CHECKPOINTS)
                .map_err(StoreError::from)?;
            let current = checkpoints
                .get(document_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current_revision = current
                .as_deref()
                .map(|value| {
                    decode_checkpoint(document_id, value)
                        .map(|checkpoint| checkpoint.checkpoint_revision)
                })
                .transpose()?;
            if current_revision != expected_checkpoint_revision {
                return Err(DocumentStoreError::CheckpointConflict {
                    expected: expected_checkpoint_revision,
                    actual: current_revision,
                });
            }
            next_checkpoint_revision = current_revision
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(DocumentStoreError::RevisionExhausted)?;
            let encoded = encode_checkpoint(next_checkpoint_revision, document_revision, bytes)?;
            checkpoints
                .insert(document_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(CheckpointSnapshot {
            document_id,
            checkpoint_revision: next_checkpoint_revision,
            document_revision,
            bytes: bytes.to_vec(),
        })
    }
}

fn durable_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn validate_bytes(
    bytes: &[u8],
    maximum: usize,
    error: DocumentStoreError,
) -> Result<(), DocumentStoreError> {
    if bytes.len() > maximum {
        return Err(error);
    }
    Ok(())
}

fn encode_document(revision: u64, bytes: &[u8]) -> Result<Vec<u8>, DocumentStoreError> {
    let length = u32::try_from(bytes.len()).map_err(|_| DocumentStoreError::DocumentTooLarge)?;
    let mut encoded = Vec::with_capacity(DOCUMENT_HEADER_BYTES + bytes.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&revision.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

fn decode_document(
    document_id: DocumentId,
    encoded: &[u8],
) -> Result<DocumentSnapshot, DocumentStoreError> {
    if encoded.len() < DOCUMENT_HEADER_BYTES {
        return Err(DocumentStoreError::Corrupt("document value is truncated"));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("document version"));
    if version != VALUE_VERSION {
        return Err(DocumentStoreError::Corrupt(
            "document value version is unsupported",
        ));
    }
    let revision = u64::from_be_bytes(encoded[2..10].try_into().expect("document revision"));
    if revision == 0 {
        return Err(DocumentStoreError::Corrupt("document revision is zero"));
    }
    let length = u32::from_be_bytes(encoded[10..14].try_into().expect("document length")) as usize;
    if length > MAX_DOCUMENT_BYTES || encoded.len() != DOCUMENT_HEADER_BYTES + length {
        return Err(DocumentStoreError::Corrupt(
            "document value length is invalid",
        ));
    }
    Ok(DocumentSnapshot {
        document_id,
        revision,
        bytes: encoded[DOCUMENT_HEADER_BYTES..].to_vec(),
    })
}

fn encode_checkpoint(
    checkpoint_revision: u64,
    document_revision: u64,
    bytes: &[u8],
) -> Result<Vec<u8>, DocumentStoreError> {
    let length = u32::try_from(bytes.len()).map_err(|_| DocumentStoreError::CheckpointTooLarge)?;
    let mut encoded = Vec::with_capacity(CHECKPOINT_HEADER_BYTES + bytes.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&checkpoint_revision.to_be_bytes());
    encoded.extend_from_slice(&document_revision.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

fn decode_checkpoint(
    document_id: DocumentId,
    encoded: &[u8],
) -> Result<CheckpointSnapshot, DocumentStoreError> {
    if encoded.len() < CHECKPOINT_HEADER_BYTES {
        return Err(DocumentStoreError::Corrupt("checkpoint value is truncated"));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("checkpoint version"));
    let checkpoint_revision =
        u64::from_be_bytes(encoded[2..10].try_into().expect("checkpoint revision"));
    let document_revision =
        u64::from_be_bytes(encoded[10..18].try_into().expect("document revision"));
    let length =
        u32::from_be_bytes(encoded[18..22].try_into().expect("checkpoint length")) as usize;
    if version != VALUE_VERSION {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value version is unsupported",
        ));
    }
    if checkpoint_revision == 0 || document_revision == 0 {
        return Err(DocumentStoreError::Corrupt("checkpoint revision is zero"));
    }
    if length > MAX_CHECKPOINT_BYTES || encoded.len() != CHECKPOINT_HEADER_BYTES + length {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value length is invalid",
        ));
    }
    Ok(CheckpointSnapshot {
        document_id,
        checkpoint_revision,
        document_revision,
        bytes: encoded[CHECKPOINT_HEADER_BYTES..].to_vec(),
    })
}

fn decode_document_key(key: &[u8]) -> Result<DocumentId, DocumentStoreError> {
    let bytes: [u8; DocumentId::BYTE_LEN] = key
        .try_into()
        .map_err(|_| DocumentStoreError::Corrupt("document key length is invalid"))?;
    Ok(DocumentId::from_bytes(bytes))
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("document does not exist")]
    DocumentNotFound,
    #[error("document bytes exceed local limit")]
    DocumentTooLarge,
    #[error("checkpoint bytes exceed local limit")]
    CheckpointTooLarge,
    #[error("document count exceeds local limit")]
    DocumentQuotaExceeded,
    #[error("document revision exhausted")]
    RevisionExhausted,
    #[error("document CAS conflict: expected {expected:?}, found {actual:?}")]
    DocumentConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("document revision conflict: expected {expected}, found {actual}")]
    DocumentRevisionConflict { expected: u64, actual: u64 },
    #[error("checkpoint CAS conflict: expected {expected:?}, found {actual:?}")]
    CheckpointConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("document repository is corrupt: {0}")]
    Corrupt(&'static str),
}
