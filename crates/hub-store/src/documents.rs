//! Account-scoped opaque document persistence.
//!
//! This repository validates storage identity and CAS bindings only. Document
//! bytes and checkpoints carry no authority, and Automerge stays above this
//! crate.

use std::collections::BTreeMap;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    document::{PersistedDocumentDescriptor, RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{DocumentIdBody, ScopeIdBody, derive_document_id, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, GovernanceOpId},
    wire::{DocumentKind, WireVersion},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

mod account_state;
pub(crate) mod origins;
mod peer_state;

pub use peer_state::{
    MAX_PEER_SYNC_STATE_BYTES, MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerSyncKey,
    PeerSyncStateSnapshot, PeerSyncStateUpdate,
};

const DOCUMENT_VALUE_VERSION: u16 = 2;
const CHECKPOINT_VALUE_VERSION: u16 = 1;
const DOCUMENT_KEY_BYTES: usize = AccountId::BYTE_LEN + DocumentId::BYTE_LEN;
const DOCUMENT_HEADER_BYTES: usize = 2 + 32 + 32 + 8 + 2 + 2 + 4;
const CHECKPOINT_HEADER_BYTES: usize = 2 + 32 + 32 + 8 + 8 + 2 + 2 + 4;
pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CHECKPOINT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DOCUMENT_HEADS: usize = hub_core::limits::DOCUMENT_SYNC_HEADS;
pub const MAX_DOCUMENTS_PER_ACCOUNT: usize = hub_core::limits::ACCOUNT_DOCUMENT_FRONTIERS_;
pub const MAX_DOCUMENTS_TOTAL: usize = 4_096;
pub const MAX_DOCUMENT_PAGE_RECORDS: usize = 256;
pub type DocumentHead = [u8; 32];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentDescriptor {
    pub account_id: AccountId,
    pub id_body: DocumentIdBody,
    pub document_id: DocumentId,
}

impl DocumentDescriptor {
    pub fn new(account_id: AccountId, id_body: DocumentIdBody) -> Result<Self, DocumentStoreError> {
        validate_id_body(&id_body)?;
        let document_id =
            derive_document_id(&id_body).map_err(|_| DocumentStoreError::InvalidDescriptor)?;
        let descriptor = Self {
            account_id,
            id_body,
            document_id,
        };
        validate_descriptor(&descriptor)?;
        Ok(descriptor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSnapshot {
    pub descriptor: DocumentDescriptor,
    pub revision: u64,
    pub heads: Vec<DocumentHead>,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentDescriptor {
    pub id_body: RelationshipDocumentIdBody,
    pub document_id: DocumentId,
}

impl RelationshipDocumentDescriptor {
    pub fn new(id_body: RelationshipDocumentIdBody) -> Result<Self, DocumentStoreError> {
        id_body
            .validate_shape()
            .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
        let document_id = hub_core::document::derive_relationship_document_id(&id_body)
            .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
        Ok(Self {
            id_body,
            document_id,
        })
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.id_body.owner_account
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentSnapshot {
    pub descriptor: RelationshipDocumentDescriptor,
    pub revision: u64,
    pub heads: Vec<DocumentHead>,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredDocumentSnapshot {
    account_id: AccountId,
    document_id: DocumentId,
    descriptor: PersistedDocumentDescriptor,
    revision: u64,
    heads: Vec<DocumentHead>,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredDocumentMetadata {
    account_id: AccountId,
    document_id: DocumentId,
    descriptor: PersistedDocumentDescriptor,
    revision: u64,
    heads: Vec<DocumentHead>,
    payload_offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RelationshipDocumentAuditSummary {
    pub(crate) descriptor: RelationshipDocumentDescriptor,
    pub(crate) revision: u64,
    pub(crate) heads: Vec<DocumentHead>,
    pub(crate) bytes: Vec<u8>,
    pub(crate) byte_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AccountViewDocumentReadSnapshot {
    pub(crate) document_id: DocumentId,
    pub(crate) descriptor: SyncDocumentDescriptor,
    pub(crate) revision: u64,
    pub(crate) heads: Vec<DocumentHead>,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSummary {
    pub descriptor: DocumentDescriptor,
    pub revision: u64,
    pub heads: Vec<DocumentHead>,
    pub byte_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPage {
    pub documents: Vec<DocumentSummary>,
    pub next_document_id: Option<DocumentId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentCatalogEntry {
    pub document_id: DocumentId,
    pub descriptor: SyncDocumentDescriptor,
    pub revision: u64,
    pub heads: Vec<DocumentHead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentCatalogPage {
    pub documents: Vec<DocumentCatalogEntry>,
    pub next_document_id: Option<DocumentId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum CheckpointKind {
    AutomergeSave = 1,
    TrustedView = 2,
}

impl TryFrom<u16> for CheckpointKind {
    type Error = DocumentStoreError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::AutomergeSave),
            2 => Ok(Self::TrustedView),
            _ => Err(DocumentStoreError::Corrupt(
                "checkpoint kind is unsupported",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointSnapshot {
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub checkpoint_revision: u64,
    pub document_revision: u64,
    pub heads: Vec<DocumentHead>,
    pub kind: CheckpointKind,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPeerCommit {
    pub document: DocumentSnapshot,
    pub peer_states: Vec<PeerSyncStateSnapshot>,
}

/// An appended document commit: the payload itself is neither copied out nor
/// returned, only its bounded summary and the committed peer state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPeerAppend {
    pub document: DocumentSummary,
    pub peer_state: PeerSyncStateSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentPeerLoad {
    pub document: Option<RelationshipDocumentSnapshot>,
    pub peer_state: Option<PeerSyncStateSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentPeerCommit {
    pub document: RelationshipDocumentSnapshot,
    pub peer_states: Vec<PeerSyncStateSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerCommitAuthority {
    governance_frontier: Vec<GovernanceOpId>,
}

impl PeerCommitAuthority {
    pub(crate) fn matches_in_write(
        &self,
        write: &redb::WriteTransaction,
        account: AccountId,
    ) -> Result<bool, crate::GovernanceStoreError> {
        Ok(
            crate::governance::persisted_frontier_in_write(write, account)?
                == self.governance_frontier,
        )
    }
    pub fn new(governance_frontier: Vec<GovernanceOpId>) -> Result<Self, DocumentStoreError> {
        validate_expected_governance_frontier(&governance_frontier)?;
        Ok(Self {
            governance_frontier,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPeerLoad {
    pub document: Option<DocumentSnapshot>,
    pub peer_state: Option<PeerSyncStateSnapshot>,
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
        account_id: AccountId,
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
        let key = document_key(account_id, document_id);
        let value = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        value
            .as_deref()
            .map(|value| decode_document(account_id, document_id, value))
            .transpose()
    }

    pub fn get_relationship(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
    ) -> Result<Option<RelationshipDocumentSnapshot>, DocumentStoreError> {
        validate_relationship_descriptor(descriptor)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let account_id = descriptor.account_id();
        let key = document_key(account_id, descriptor.document_id);
        let value = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let snapshot = value
            .as_deref()
            .map(|value| decode_relationship_document(account_id, descriptor.document_id, value))
            .transpose()?;
        if let Some(snapshot) = snapshot.as_ref()
            && snapshot.descriptor != *descriptor
        {
            return Err(DocumentStoreError::DescriptorConflict);
        }
        Ok(snapshot)
    }

    pub fn get_with_peer_sync_state(
        &self,
        account_id: AccountId,
        document_id: DocumentId,
        peer_key: PeerSyncKey,
    ) -> Result<DocumentPeerLoad, DocumentStoreError> {
        validate_peer_key(peer_key)?;
        if peer_key.account_id != account_id || peer_key.document_id != document_id {
            return Err(DocumentStoreError::PeerSyncScopeMismatch);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let document_key = document_key(account_id, document_id);
        let document = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?
            .get(document_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_document(account_id, document_id, value.value()))
            .transpose()?;
        let encoded_peer_key = peer_state::encode_key(peer_key);
        let peer_state = read
            .open_table(schema::PEER_SYNC_STATES)
            .map_err(StoreError::from)?
            .get(encoded_peer_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| peer_state::decode_value(peer_key, value.value()))
            .transpose()?;
        Ok(DocumentPeerLoad {
            document,
            peer_state,
        })
    }

    /// One MVCC snapshot of strictly decoded document metadata and peer state.
    /// The borrowed document value is never copied or history-decoded here.
    /// A revision cache may reuse schema validation only for this exact summary;
    /// this metadata conveys no current peer or manifest authorization.
    pub fn summary_with_peer_sync_state(
        &self,
        account_id: AccountId,
        document_id: DocumentId,
        peer_key: PeerSyncKey,
    ) -> Result<(Option<DocumentSummary>, Option<PeerSyncStateSnapshot>), DocumentStoreError> {
        validate_peer_key(peer_key)?;
        if peer_key.account_id != account_id || peer_key.document_id != document_id {
            return Err(DocumentStoreError::PeerSyncScopeMismatch);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let key = document_key(account_id, document_id);
        let document = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| -> Result<DocumentSummary, DocumentStoreError> {
                let metadata =
                    decode_stored_document_metadata(account_id, document_id, value.value())?;
                Ok(DocumentSummary {
                    descriptor: DocumentDescriptor {
                        account_id,
                        document_id,
                        id_body: metadata
                            .descriptor
                            .account
                            .ok_or(DocumentStoreError::DescriptorConflict)?,
                    },
                    revision: metadata.revision,
                    heads: metadata.heads,
                    byte_len: value.value().len() - metadata.payload_offset,
                })
            })
            .transpose()?;
        let peer_state = read
            .open_table(schema::PEER_SYNC_STATES)
            .map_err(StoreError::from)?
            .get(peer_state::encode_key(peer_key).as_slice())
            .map_err(StoreError::from)?
            .map(|value| peer_state::decode_value(peer_key, value.value()))
            .transpose()?;
        Ok((document, peer_state))
    }

    pub fn get_relationship_with_peer_sync_state(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        peer_key: PeerSyncKey,
    ) -> Result<RelationshipDocumentPeerLoad, DocumentStoreError> {
        validate_relationship_descriptor(descriptor)?;
        validate_peer_key(peer_key)?;
        let account_id = descriptor.account_id();
        if peer_key.account_id != account_id || peer_key.document_id != descriptor.document_id {
            return Err(DocumentStoreError::PeerSyncScopeMismatch);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let document = load_relationship_document_in_read(&read, descriptor)?;
        let encoded_peer_key = peer_state::encode_key(peer_key);
        let peer_state = read
            .open_table(schema::PEER_SYNC_STATES)
            .map_err(StoreError::from)?
            .get(encoded_peer_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| peer_state::decode_value(peer_key, value.value()))
            .transpose()?;
        Ok(RelationshipDocumentPeerLoad {
            document,
            peer_state,
        })
    }

    pub fn compare_and_replace(
        &self,
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
    ) -> Result<DocumentSnapshot, DocumentStoreError> {
        self.compare_and_replace_with_peer_states(descriptor, expected_revision, heads, bytes, &[])
            .map(|commit| commit.document)
    }

    pub fn compare_and_replace_with_peer_states(
        &self,
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
        peer_updates: &[PeerSyncStateUpdate],
    ) -> Result<DocumentPeerCommit, DocumentStoreError> {
        self.compare_and_replace_peer_states(
            descriptor,
            expected_revision,
            heads,
            bytes,
            PeerStateWrite::Replace(peer_updates),
        )
    }

    pub fn compare_and_replace_with_peer_state(
        &self,
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        heads: &[DocumentHead],
        bytes: &[u8],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<DocumentPeerCommit, DocumentStoreError> {
        self.compare_and_replace_peer_states(
            descriptor,
            expected_revision,
            heads,
            bytes,
            PeerStateWrite::MergeOne {
                update: peer_update,
                expected_authority,
            },
        )
    }

    /// Appends bytes to the exact summarized payload and merges one peer state
    /// in one transaction. The payload stays one opaque byte sequence (for
    /// Automerge, a document chunk followed by change chunks), so callers send
    /// a delta instead of re-encoding history; they compact by replacing it.
    pub fn compare_and_append_with_peer_state(
        &self,
        expected: &DocumentSummary,
        expected_authority: &PeerCommitAuthority,
        heads: &[DocumentHead],
        appended: &[u8],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<DocumentPeerAppend, DocumentStoreError> {
        let descriptor = &expected.descriptor;
        validate_descriptor(descriptor)?;
        validate_heads(heads)?;
        validate_peer_updates(
            descriptor.account_id,
            descriptor.document_id,
            std::slice::from_ref(peer_update),
        )?;
        let byte_len = expected
            .byte_len
            .checked_add(appended.len())
            .filter(|len| *len <= MAX_DOCUMENT_BYTES)
            .ok_or(DocumentStoreError::DocumentTooLarge)?;
        let key = document_key(descriptor.account_id, descriptor.document_id);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        enforce_governance_frontier(
            &write,
            descriptor.account_id,
            &expected_authority.governance_frontier,
        )?;
        let (revision, payload) = {
            let table = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let row = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            let metadata = decode_stored_document_metadata(
                descriptor.account_id,
                descriptor.document_id,
                row.value(),
            )?;
            if metadata.revision != expected.revision {
                return Err(DocumentStoreError::DocumentConflict {
                    expected: Some(expected.revision),
                    actual: Some(metadata.revision),
                });
            }
            let stored = &row.value()[metadata.payload_offset..];
            if metadata.descriptor.account.as_ref() != Some(&descriptor.id_body)
                || metadata.heads != expected.heads
                || stored.len() != expected.byte_len
            {
                return Err(DocumentStoreError::DescriptorConflict);
            }
            let mut payload = Vec::with_capacity(byte_len);
            payload.extend_from_slice(stored);
            payload.extend_from_slice(appended);
            let revision = metadata
                .revision
                .checked_add(1)
                .ok_or(DocumentStoreError::RevisionExhausted)?;
            (revision, payload)
        };
        let peer_states = prepare_merged_peer_update(
            &write,
            descriptor.account_id,
            descriptor.document_id,
            peer_update,
        )?;
        let peer_state = peer_states
            .iter()
            .find(|state| state.key == peer_update.key)
            .cloned()
            .ok_or(DocumentStoreError::PeerSyncScopeMismatch)?;
        remove_peer_states(&write, descriptor.account_id, descriptor.document_id)?;
        let encoded = encode_document(descriptor, revision, heads, &payload)?;
        account_state::upsert_in_write(
            &write,
            descriptor.account_id,
            key.as_slice(),
            encoded.as_slice(),
        )?;
        write
            .open_table(schema::CHECKPOINTS)
            .map_err(StoreError::from)?
            .remove(key.as_slice())
            .map_err(StoreError::from)?;
        persist_peer_states(&write, &peer_states)?;
        write.commit().map_err(StoreError::from)?;
        Ok(DocumentPeerAppend {
            document: DocumentSummary {
                descriptor: descriptor.clone(),
                revision,
                heads: heads.to_vec(),
                byte_len,
            },
            peer_state,
        })
    }

    pub fn commit_peer_state_only(
        &self,
        descriptor: &DocumentDescriptor,
        expected_revision: u64,
        expected_authority: &PeerCommitAuthority,
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<DocumentPeerCommit, DocumentStoreError> {
        validate_descriptor(descriptor)?;
        validate_peer_updates(
            descriptor.account_id,
            descriptor.document_id,
            std::slice::from_ref(peer_update),
        )?;
        let key = document_key(descriptor.account_id, descriptor.document_id);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        enforce_governance_frontier(
            &write,
            descriptor.account_id,
            &expected_authority.governance_frontier,
        )?;
        let current = {
            let documents = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let current = documents
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            decode_document(descriptor.account_id, descriptor.document_id, &current)?
        };
        if current.descriptor != *descriptor {
            return Err(DocumentStoreError::DescriptorConflict);
        }
        if current.revision != expected_revision {
            return Err(DocumentStoreError::DocumentConflict {
                expected: Some(expected_revision),
                actual: Some(current.revision),
            });
        }
        let peer_states = prepare_merged_peer_update(
            &write,
            descriptor.account_id,
            descriptor.document_id,
            peer_update,
        )?;
        remove_peer_states(&write, descriptor.account_id, descriptor.document_id)?;
        persist_peer_states(&write, &peer_states)?;
        write.commit().map_err(StoreError::from)?;
        Ok(DocumentPeerCommit {
            document: current,
            peer_states,
        })
    }

    /// Peer-state-only CAS with bounded borrowed document metadata. The
    /// document payload is unchanged and is neither copied nor returned.
    pub fn commit_peer_state_only_summary(
        &self,
        expected: &DocumentSummary,
        expected_authority: &PeerCommitAuthority,
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<PeerSyncStateSnapshot, DocumentStoreError> {
        let descriptor = &expected.descriptor;
        validate_descriptor(descriptor)?;
        validate_peer_updates(
            descriptor.account_id,
            descriptor.document_id,
            std::slice::from_ref(peer_update),
        )?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        enforce_governance_frontier(
            &write,
            descriptor.account_id,
            &expected_authority.governance_frontier,
        )?;
        {
            let table = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let key = document_key(descriptor.account_id, descriptor.document_id);
            let row = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            let metadata = decode_stored_document_metadata(
                descriptor.account_id,
                descriptor.document_id,
                row.value(),
            )?;
            if metadata.revision != expected.revision {
                return Err(DocumentStoreError::DocumentConflict {
                    expected: Some(expected.revision),
                    actual: Some(metadata.revision),
                });
            }
            if metadata.descriptor.account.as_ref() != Some(&descriptor.id_body)
                || metadata.heads != expected.heads
                || row.value().len() - metadata.payload_offset != expected.byte_len
            {
                return Err(DocumentStoreError::DescriptorConflict);
            }
        }
        let peer_states = prepare_merged_peer_update(
            &write,
            descriptor.account_id,
            descriptor.document_id,
            peer_update,
        )?;
        let committed = peer_states
            .iter()
            .find(|state| state.key == peer_update.key)
            .cloned()
            .ok_or(DocumentStoreError::PeerSyncScopeMismatch)?;
        remove_peer_states(&write, descriptor.account_id, descriptor.document_id)?;
        persist_peer_states(&write, &peer_states)?;
        write.commit().map_err(StoreError::from)?;
        Ok(committed)
    }

    pub fn compare_and_replace_relationship_with_peer_state(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        heads: &[DocumentHead],
        bytes: &[u8],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<RelationshipDocumentPeerCommit, DocumentStoreError> {
        self.compare_and_replace_relationship_peer_states(
            descriptor,
            expected_revision,
            heads,
            bytes,
            PeerStateWrite::MergeOne {
                update: peer_update,
                expected_authority,
            },
        )
    }

    fn compare_and_replace_relationship_peer_states(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
        peer_write: PeerStateWrite<'_>,
    ) -> Result<RelationshipDocumentPeerCommit, DocumentStoreError> {
        validate_relationship_descriptor(descriptor)?;
        validate_heads(heads)?;
        let account_id = descriptor.account_id();
        validate_peer_updates(account_id, descriptor.document_id, peer_write.updates())?;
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
        if let Some(authority) = peer_write.expected_authority() {
            enforce_governance_frontier(&write, account_id, &authority.governance_frontier)?;
        }
        if !crate::relationship::reservation::is_materialized_in_write(
            &write,
            account_id,
            descriptor.document_id,
            &descriptor.id_body,
        )? {
            return Err(DocumentStoreError::RelationshipReservationUnavailable);
        }
        let current = load_relationship_document_in_write(&write, descriptor)?;
        let current_revision = current.as_ref().map(|snapshot| snapshot.revision);
        if current_revision != expected_revision {
            return Err(DocumentStoreError::DocumentConflict {
                expected: expected_revision,
                actual: current_revision,
            });
        }
        let peer_states = match peer_write {
            PeerStateWrite::Replace(updates) => {
                prepare_peer_updates(&write, account_id, descriptor.document_id, updates)?
            }
            PeerStateWrite::MergeOne { update, .. } => {
                prepare_merged_peer_update(&write, account_id, descriptor.document_id, update)?
            }
        };
        let document = replace_relationship_document_in_transaction(
            &write,
            descriptor,
            expected_revision,
            heads,
            bytes,
        )?;
        remove_peer_states(&write, account_id, descriptor.document_id)?;
        persist_peer_states(&write, &peer_states)?;
        write.commit().map_err(StoreError::from)?;
        Ok(RelationshipDocumentPeerCommit {
            document,
            peer_states,
        })
    }

    fn compare_and_replace_peer_states(
        &self,
        descriptor: &DocumentDescriptor,
        expected_revision: Option<u64>,
        heads: &[DocumentHead],
        bytes: &[u8],
        peer_write: PeerStateWrite<'_>,
    ) -> Result<DocumentPeerCommit, DocumentStoreError> {
        validate_descriptor(descriptor)?;
        validate_heads(heads)?;
        validate_peer_updates(
            descriptor.account_id,
            descriptor.document_id,
            peer_write.updates(),
        )?;
        validate_bytes(
            bytes,
            MAX_DOCUMENT_BYTES,
            DocumentStoreError::DocumentTooLarge,
        )?;
        let key = document_key(descriptor.account_id, descriptor.document_id);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        if let Some(authority) = peer_write.expected_authority() {
            enforce_governance_frontier(
                &write,
                descriptor.account_id,
                &authority.governance_frontier,
            )?;
        }
        let next_revision;
        {
            let documents = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let current = documents
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current = current
                .as_deref()
                .map(|value| decode_document(descriptor.account_id, descriptor.document_id, value))
                .transpose()?;
            let current_revision = current.as_ref().map(|snapshot| snapshot.revision);
            if current_revision != expected_revision {
                return Err(DocumentStoreError::DocumentConflict {
                    expected: expected_revision,
                    actual: current_revision,
                });
            }
            if current
                .as_ref()
                .is_some_and(|snapshot| snapshot.descriptor != *descriptor)
            {
                return Err(DocumentStoreError::DescriptorConflict);
            }
            if current.is_none() {
                enforce_create_quotas(&documents, descriptor.account_id)?;
            }
            next_revision = current_revision
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(DocumentStoreError::RevisionExhausted)?;
        }
        let peer_states = match peer_write {
            PeerStateWrite::Replace(updates) => prepare_peer_updates(
                &write,
                descriptor.account_id,
                descriptor.document_id,
                updates,
            )?,
            PeerStateWrite::MergeOne { update, .. } => prepare_merged_peer_update(
                &write,
                descriptor.account_id,
                descriptor.document_id,
                update,
            )?,
        };
        remove_peer_states(&write, descriptor.account_id, descriptor.document_id)?;
        let encoded = encode_document(descriptor, next_revision, heads, bytes)?;
        account_state::upsert_in_write(
            &write,
            descriptor.account_id,
            key.as_slice(),
            encoded.as_slice(),
        )?;
        write
            .open_table(schema::CHECKPOINTS)
            .map_err(StoreError::from)?
            .remove(key.as_slice())
            .map_err(StoreError::from)?;
        persist_peer_states(&write, &peer_states)?;
        write.commit().map_err(StoreError::from)?;
        Ok(DocumentPeerCommit {
            document: DocumentSnapshot {
                descriptor: descriptor.clone(),
                revision: next_revision,
                heads: heads.to_vec(),
                bytes: bytes.to_vec(),
            },
            peer_states,
        })
    }

    pub fn peer_sync_state(
        &self,
        key: PeerSyncKey,
    ) -> Result<Option<PeerSyncStateSnapshot>, DocumentStoreError> {
        validate_peer_key(key)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let states = read
            .open_table(schema::PEER_SYNC_STATES)
            .map_err(StoreError::from)?;
        let encoded_key = peer_state::encode_key(key);
        let value = states
            .get(encoded_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        value
            .as_deref()
            .map(|value| peer_state::decode_value(key, value))
            .transpose()
    }

    /// SW-17: whether this store holds sync state with the peer device for any of `documents`,
    /// that is whether the device ever synced one of them with this device. One read, one key
    /// lookup per document, stopping at the first held.
    pub fn synced_with_peer(
        &self,
        account_id: AccountId,
        peer_device_id: DeviceId,
        peer_generation: u32,
        documents: &[DocumentId],
    ) -> Result<bool, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let states = read
            .open_table(schema::PEER_SYNC_STATES)
            .map_err(StoreError::from)?;
        for document_id in documents {
            let key = PeerSyncKey::new(account_id, *document_id, peer_device_id, peer_generation)?;
            if states
                .get(peer_state::encode_key(key).as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn list_page(
        &self,
        account_id: AccountId,
        after_document_id: Option<DocumentId>,
        max_records: usize,
    ) -> Result<DocumentPage, DocumentStoreError> {
        if max_records == 0 || max_records > MAX_DOCUMENT_PAGE_RECORDS {
            return Err(DocumentStoreError::InvalidPageRequest);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let documents = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        if let Some(cursor) = after_document_id {
            let key = document_key(account_id, cursor);
            let value = documents
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(DocumentStoreError::InvalidPageCursor)?;
            decode_document(account_id, cursor, value.value())?;
        }
        let start = document_key(
            account_id,
            after_document_id.unwrap_or_else(|| DocumentId::from_bytes([0; 32])),
        );
        let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
        let mut summaries = Vec::with_capacity(max_records);
        let mut has_more = false;
        for entry in documents
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let (_, document_id) = decode_document_key(key.value())?;
            if after_document_id == Some(document_id) {
                continue;
            }
            let stored = decode_stored_document(account_id, document_id, value.value())?;
            if stored.descriptor.account.is_none() {
                continue;
            }
            if summaries.len() == max_records {
                has_more = true;
                break;
            }
            let snapshot = account_snapshot(stored)?;
            summaries.push(DocumentSummary {
                descriptor: snapshot.descriptor,
                revision: snapshot.revision,
                heads: snapshot.heads,
                byte_len: snapshot.bytes.len(),
            });
        }
        Ok(DocumentPage {
            next_document_id: has_more.then(|| {
                summaries
                    .last()
                    .expect("non-empty bounded document page")
                    .descriptor
                    .document_id
            }),
            documents: summaries,
        })
    }

    /// Explicit AL6 prerequisite only: retain deterministic original metadata
    /// while the exact document snapshot is still held. No producer or detach
    /// calls this automatically. Original signatures/source/container authority
    /// must be checked above Store; this metadata grants no authority.
    pub fn retain_origin_descriptor(
        &self,
        expected: &DocumentSnapshot,
    ) -> Result<(), DocumentStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        retain_origin_descriptor_in_transaction(&write, expected)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// The account's activity documents, which device sync no longer carries: they hold only
    /// retired activity operations (P-ACCOUNT-LOG AL5).
    pub fn activity_descriptors(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<DocumentIdBody>, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let documents = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let start = document_key(account_id, DocumentId::from_bytes([0; 32]));
        let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
        let mut activity = Vec::new();
        for entry in documents
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let (_, document_id) = decode_document_key(key.value())?;
            let metadata = decode_stored_document_metadata(account_id, document_id, value.value())?;
            if let Some(body) = metadata.descriptor.account
                && body.document_kind == DocumentKind::ACTIVITY
            {
                activity.push(body);
            }
        }
        Ok(activity)
    }

    /// The account's synced documents: all but its activity documents.
    pub fn catalog_entries(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<DocumentCatalogEntry>, DocumentStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let documents = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let start = document_key(account_id, DocumentId::from_bytes([0; 32]));
        let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
        let mut entries = Vec::new();
        for entry in documents
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let (key_account_id, document_id) = decode_document_key(key.value())?;
            if key_account_id != account_id {
                return Err(DocumentStoreError::Corrupt(
                    "document catalog key escapes account range",
                ));
            }
            let metadata = decode_stored_document_metadata(account_id, document_id, value.value())?;
            if !is_synced(&metadata.descriptor) {
                continue;
            }
            entries.push(DocumentCatalogEntry {
                document_id,
                descriptor: sync_document_descriptor(metadata.descriptor)?,
                revision: metadata.revision,
                heads: metadata.heads,
            });
            if entries.len() > MAX_DOCUMENTS_PER_ACCOUNT {
                return Err(DocumentStoreError::AccountDocumentQuotaExceeded);
            }
        }
        Ok(entries)
    }

    /// One page of [`Self::catalog_entries`].
    pub fn catalog_page(
        &self,
        account_id: AccountId,
        after_document_id: Option<DocumentId>,
        max_records: usize,
    ) -> Result<DocumentCatalogPage, DocumentStoreError> {
        if max_records == 0 || max_records > MAX_DOCUMENT_PAGE_RECORDS {
            return Err(DocumentStoreError::InvalidPageRequest);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let documents = read
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        if let Some(cursor) = after_document_id {
            let key = document_key(account_id, cursor);
            let value = documents
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(DocumentStoreError::InvalidPageCursor)?;
            let cursor = decode_stored_document_metadata(account_id, cursor, value.value())?;
            if !is_synced(&cursor.descriptor) {
                return Err(DocumentStoreError::InvalidPageCursor);
            }
        }

        let start = document_key(
            account_id,
            after_document_id.unwrap_or_else(|| DocumentId::from_bytes([0; 32])),
        );
        let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
        let mut entries = Vec::with_capacity(max_records);
        let mut has_more = false;
        for entry in documents
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let (key_account_id, document_id) = decode_document_key(key.value())?;
            if key_account_id != account_id {
                return Err(DocumentStoreError::Corrupt(
                    "document catalog key escapes account range",
                ));
            }
            if after_document_id == Some(document_id) {
                continue;
            }
            let metadata = decode_stored_document_metadata(account_id, document_id, value.value())?;
            if !is_synced(&metadata.descriptor) {
                continue;
            }
            if entries.len() == max_records {
                has_more = true;
                break;
            }
            entries.push(DocumentCatalogEntry {
                document_id,
                descriptor: sync_document_descriptor(metadata.descriptor)?,
                revision: metadata.revision,
                heads: metadata.heads,
            });
        }
        Ok(DocumentCatalogPage {
            next_document_id: has_more.then(|| {
                entries
                    .last()
                    .expect("non-empty bounded document catalog page")
                    .document_id
            }),
            documents: entries,
        })
    }

    pub fn checkpoint(
        &self,
        account_id: AccountId,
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
        let key = document_key(account_id, document_id);
        let value = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        value
            .as_deref()
            .map(|value| decode_checkpoint(account_id, document_id, value))
            .transpose()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn replace_checkpoint(
        &self,
        account_id: AccountId,
        document_id: DocumentId,
        expected_checkpoint_revision: Option<u64>,
        document_revision: u64,
        heads: &[DocumentHead],
        kind: CheckpointKind,
        bytes: &[u8],
    ) -> Result<CheckpointSnapshot, DocumentStoreError> {
        validate_heads(heads)?;
        validate_bytes(
            bytes,
            MAX_CHECKPOINT_BYTES,
            DocumentStoreError::CheckpointTooLarge,
        )?;
        let key = document_key(account_id, document_id);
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
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            let document = decode_document(account_id, document_id, &document)?;
            if document.revision != document_revision {
                return Err(DocumentStoreError::DocumentRevisionConflict {
                    expected: document_revision,
                    actual: document.revision,
                });
            }
            if document.heads != heads {
                return Err(DocumentStoreError::DocumentHeadsConflict);
            }
            let mut checkpoints = write
                .open_table(schema::CHECKPOINTS)
                .map_err(StoreError::from)?;
            let current = checkpoints
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current_revision = current
                .as_deref()
                .map(|value| {
                    decode_checkpoint(account_id, document_id, value)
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
            let encoded = encode_checkpoint(
                account_id,
                document_id,
                next_checkpoint_revision,
                document_revision,
                heads,
                kind,
                bytes,
            )?;
            checkpoints
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(CheckpointSnapshot {
            account_id,
            document_id,
            checkpoint_revision: next_checkpoint_revision,
            document_revision,
            heads: heads.to_vec(),
            kind,
            bytes: bytes.to_vec(),
        })
    }

    pub fn detach(
        &self,
        account_id: AccountId,
        document_id: DocumentId,
        expected_revision: u64,
    ) -> Result<DocumentSnapshot, DocumentStoreError> {
        let key = document_key(account_id, document_id);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let snapshot = {
            let documents = write
                .open_table(schema::DOCUMENTS)
                .map_err(StoreError::from)?;
            let encoded = documents
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(DocumentStoreError::DocumentNotFound)?;
            let snapshot = decode_document(account_id, document_id, &encoded)?;
            if snapshot.revision != expected_revision {
                return Err(DocumentStoreError::DocumentRevisionConflict {
                    expected: expected_revision,
                    actual: snapshot.revision,
                });
            }
            drop(documents);
            if !account_state::remove_in_write(&write, account_id, key.as_slice())? {
                return Err(DocumentStoreError::DocumentNotFound);
            }
            snapshot
        };
        write
            .open_table(schema::CHECKPOINTS)
            .map_err(StoreError::from)?
            .remove(key.as_slice())
            .map_err(StoreError::from)?;
        remove_peer_states(&write, account_id, document_id)?;
        write.commit().map_err(StoreError::from)?;
        Ok(snapshot)
    }
}

/// Reusable by a future gated producer's atomic transaction. It is not wired
/// into ordinary upsert, detach, sync, activation or recovery.
pub(crate) fn retain_origin_descriptor_in_transaction(
    write: &redb::WriteTransaction,
    expected: &DocumentSnapshot,
) -> Result<(), DocumentStoreError> {
    validate_descriptor(&expected.descriptor)?;
    if expected.descriptor.id_body.document_kind != DocumentKind::ACCOUNT_CORE {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    let account = expected.descriptor.account_id;
    let id = expected.descriptor.document_id;
    let key = document_key(account, id);
    let encoded = write
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec())
        .ok_or(DocumentStoreError::DocumentNotFound)?;
    let actual = decode_document(account, id, &encoded)?;
    if actual.revision != expected.revision {
        return Err(DocumentStoreError::DocumentRevisionConflict {
            expected: expected.revision,
            actual: actual.revision,
        });
    }
    if actual != *expected {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    origins::retain_from_encoded_in_write(write, account, key.as_slice(), &encoded)
}

/// The existing generic document CAS writer, without its outer transaction.
/// Used to commit a private policy source operation and its document together.
pub(crate) fn replace_document_in_transaction(
    write: &redb::WriteTransaction,
    descriptor: &DocumentDescriptor,
    expected_revision: Option<u64>,
    heads: &[DocumentHead],
    bytes: &[u8],
) -> Result<DocumentSnapshot, DocumentStoreError> {
    validate_descriptor(descriptor)?;
    validate_heads(heads)?;
    validate_bytes(
        bytes,
        MAX_DOCUMENT_BYTES,
        DocumentStoreError::DocumentTooLarge,
    )?;
    let key = document_key(descriptor.account_id, descriptor.document_id);
    let current = {
        let documents = write
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        let current = documents
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|r| decode_document(descriptor.account_id, descriptor.document_id, r.value()))
            .transpose()?;
        if current.is_none() {
            enforce_create_quotas(&documents, descriptor.account_id)?;
        }
        current
    };
    let actual = current.as_ref().map(|r| r.revision);
    if actual != expected_revision {
        return Err(DocumentStoreError::DocumentConflict {
            expected: expected_revision,
            actual,
        });
    }
    if current
        .as_ref()
        .is_some_and(|r| r.descriptor != *descriptor)
    {
        return Err(DocumentStoreError::DescriptorConflict);
    }
    let revision = actual
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(DocumentStoreError::RevisionExhausted)?;
    let encoded = encode_document(descriptor, revision, heads, bytes)?;
    remove_peer_states(write, descriptor.account_id, descriptor.document_id)?;
    account_state::upsert_in_write(
        write,
        descriptor.account_id,
        key.as_slice(),
        encoded.as_slice(),
    )?;
    write
        .open_table(schema::CHECKPOINTS)
        .map_err(StoreError::from)?
        .remove(key.as_slice())
        .map_err(StoreError::from)?;
    Ok(DocumentSnapshot {
        descriptor: descriptor.clone(),
        revision,
        heads: heads.to_vec(),
        bytes: bytes.to_vec(),
    })
}

pub(crate) fn create_document_in_transaction(
    write: &redb::WriteTransaction,
    descriptor: &DocumentDescriptor,
    heads: &[DocumentHead],
    bytes: &[u8],
) -> Result<DocumentSnapshot, DocumentStoreError> {
    validate_descriptor(descriptor)?;
    validate_heads(heads)?;
    validate_bytes(
        bytes,
        MAX_DOCUMENT_BYTES,
        DocumentStoreError::DocumentTooLarge,
    )?;
    let key = document_key(descriptor.account_id, descriptor.document_id);
    let documents = write
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let current = documents
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    if let Some(current) = current {
        let actual = decode_document(descriptor.account_id, descriptor.document_id, &current)?;
        return Err(DocumentStoreError::DocumentConflict {
            expected: None,
            actual: Some(actual.revision),
        });
    }
    enforce_create_quotas(&documents, descriptor.account_id)?;
    let revision = 1;
    let encoded = encode_document(descriptor, revision, heads, bytes)?;
    drop(documents);
    account_state::upsert_in_write(write, descriptor.account_id, key.as_slice(), &encoded)?;
    Ok(DocumentSnapshot {
        descriptor: descriptor.clone(),
        revision,
        heads: heads.to_vec(),
        bytes: bytes.to_vec(),
    })
}

pub(crate) fn replace_relationship_document_in_transaction(
    write: &redb::WriteTransaction,
    descriptor: &RelationshipDocumentDescriptor,
    expected_revision: Option<u64>,
    heads: &[DocumentHead],
    bytes: &[u8],
) -> Result<RelationshipDocumentSnapshot, DocumentStoreError> {
    validate_relationship_descriptor(descriptor)?;
    validate_heads(heads)?;
    validate_bytes(
        bytes,
        MAX_DOCUMENT_BYTES,
        DocumentStoreError::DocumentTooLarge,
    )?;
    let account_id = descriptor.account_id();
    let key = document_key(account_id, descriptor.document_id);
    let documents = write
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let current = documents
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let current = current
        .as_deref()
        .map(|value| decode_relationship_document(account_id, descriptor.document_id, value))
        .transpose()?;
    let actual_revision = current.as_ref().map(|snapshot| snapshot.revision);
    if actual_revision != expected_revision {
        return Err(DocumentStoreError::DocumentConflict {
            expected: expected_revision,
            actual: actual_revision,
        });
    }
    if let Some(current) = current.as_ref() {
        if current.descriptor != *descriptor {
            return Err(DocumentStoreError::DescriptorConflict);
        }
    } else {
        enforce_create_quotas(&documents, account_id)?;
    }
    let revision = actual_revision
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(DocumentStoreError::RevisionExhausted)?;
    let persisted = PersistedDocumentDescriptor::relationship(descriptor.id_body.clone());
    let encoded = encode_persisted_document(
        account_id,
        descriptor.document_id,
        &persisted,
        revision,
        heads,
        bytes,
    )?;
    drop(documents);
    account_state::upsert_in_write(write, account_id, key.as_slice(), &encoded)?;
    Ok(RelationshipDocumentSnapshot {
        descriptor: descriptor.clone(),
        revision,
        heads: heads.to_vec(),
        bytes: bytes.to_vec(),
    })
}

pub(crate) fn load_relationship_document_in_read(
    read: &redb::ReadTransaction,
    descriptor: &RelationshipDocumentDescriptor,
) -> Result<Option<RelationshipDocumentSnapshot>, DocumentStoreError> {
    validate_relationship_descriptor(descriptor)?;
    let account_id = descriptor.account_id();
    let key = document_key(account_id, descriptor.document_id);
    let table = read
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let snapshot = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            decode_relationship_document(account_id, descriptor.document_id, value.value())
        })
        .transpose()?;
    if let Some(snapshot) = snapshot.as_ref()
        && snapshot.descriptor != *descriptor
    {
        return Err(DocumentStoreError::DescriptorConflict);
    }
    Ok(snapshot)
}

pub(crate) fn load_relationship_document_in_write(
    write: &redb::WriteTransaction,
    descriptor: &RelationshipDocumentDescriptor,
) -> Result<Option<RelationshipDocumentSnapshot>, DocumentStoreError> {
    validate_relationship_descriptor(descriptor)?;
    let account_id = descriptor.account_id();
    let key = document_key(account_id, descriptor.document_id);
    let table = write
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let snapshot = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            decode_relationship_document(account_id, descriptor.document_id, value.value())
        })
        .transpose()?;
    if let Some(snapshot) = snapshot.as_ref()
        && snapshot.descriptor != *descriptor
    {
        return Err(DocumentStoreError::DescriptorConflict);
    }
    Ok(snapshot)
}

pub(crate) fn audit_documents(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let documents = read.open_table(schema::DOCUMENTS)?;
    let checkpoints = read.open_table(schema::CHECKPOINTS)?;
    let peer_states = read.open_table(schema::PEER_SYNC_STATES)?;
    if documents.len()? > MAX_DOCUMENTS_TOTAL as u64 {
        return Err(StoreError::Corrupt("document total quota exceeded"));
    }
    if checkpoints.len()? > MAX_DOCUMENTS_TOTAL as u64 {
        return Err(StoreError::Corrupt("checkpoint total quota exceeded"));
    }
    let max_peer_rows = MAX_DOCUMENTS_TOTAL
        .checked_mul(MAX_PEER_SYNC_STATES_PER_DOCUMENT)
        .expect("fixed peer-state bound");
    if peer_states.len()? > max_peer_rows as u64 {
        return Err(StoreError::Corrupt("peer sync state total quota exceeded"));
    }
    account_state::audit(&read, &documents)?;
    origins::audit(&read).map_err(map_audit_error)?;
    let mut account_counts = BTreeMap::<AccountId, usize>::new();
    for entry in documents.iter()? {
        let (key, value) = entry?;
        let (account_id, document_id) =
            decode_document_key(key.value()).map_err(map_audit_error)?;
        decode_stored_document(account_id, document_id, value.value()).map_err(map_audit_error)?;
        let count = account_counts.entry(account_id).or_default();
        *count = count
            .checked_add(1)
            .ok_or(StoreError::Corrupt("document account quota overflow"))?;
        if *count > MAX_DOCUMENTS_PER_ACCOUNT {
            return Err(StoreError::Corrupt("document account quota exceeded"));
        }
    }
    for entry in checkpoints.iter()? {
        let (key, value) = entry?;
        let (account_id, document_id) =
            decode_document_key(key.value()).map_err(map_audit_error)?;
        let checkpoint =
            decode_checkpoint(account_id, document_id, value.value()).map_err(map_audit_error)?;
        let document = documents
            .get(key.value())?
            .ok_or(StoreError::Corrupt("checkpoint has no document"))?;
        let document = decode_stored_document(account_id, document_id, document.value())
            .map_err(map_audit_error)?;
        if checkpoint.document_revision != document.revision || checkpoint.heads != document.heads {
            return Err(StoreError::Corrupt("checkpoint binding is stale"));
        }
    }
    let mut peer_counts = BTreeMap::<(AccountId, DocumentId), usize>::new();
    for entry in peer_states.iter()? {
        let (key, value) = entry?;
        let key = peer_state::decode_key(key.value()).map_err(map_audit_error)?;
        peer_state::decode_value(key, value.value()).map_err(map_audit_error)?;
        let document_key = document_key(key.account_id, key.document_id);
        if documents.get(document_key.as_slice())?.is_none() {
            return Err(StoreError::Corrupt("peer sync state has no document"));
        }
        let count = peer_counts
            .entry((key.account_id, key.document_id))
            .or_default();
        *count = count
            .checked_add(1)
            .ok_or(StoreError::Corrupt("peer sync state count overflow"))?;
        if *count > MAX_PEER_SYNC_STATES_PER_DOCUMENT {
            return Err(StoreError::Corrupt("peer sync state count exceeds quota"));
        }
    }
    Ok(())
}

pub(crate) fn relationship_document_inventory(
    read: &redb::ReadTransaction,
) -> Result<BTreeMap<(AccountId, DocumentId), RelationshipDocumentAuditSummary>, DocumentStoreError>
{
    let documents = read
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let mut inventory = BTreeMap::new();
    for entry in documents.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (account_id, document_id) = decode_document_key(key.value())?;
        let stored = decode_stored_document(account_id, document_id, value.value())?;
        if stored.descriptor.relationship.is_none() {
            continue;
        }
        let snapshot = relationship_snapshot(stored)?;
        let summary = RelationshipDocumentAuditSummary {
            descriptor: snapshot.descriptor,
            revision: snapshot.revision,
            heads: snapshot.heads,
            bytes: snapshot.bytes.clone(),
            byte_len: snapshot.bytes.len(),
        };
        if inventory
            .insert((account_id, document_id), summary)
            .is_some()
        {
            return Err(DocumentStoreError::Corrupt(
                "duplicate relationship document identity",
            ));
        }
    }
    Ok(inventory)
}

/// Every document of `account_id`, for its account-view evidence. Activity documents stay in:
/// their retired operations still link their device chains (P-ACCOUNT-LOG AL2).
pub(crate) fn account_view_documents_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<AccountViewDocumentReadSnapshot>, DocumentStoreError> {
    let documents = read
        .open_table(schema::DOCUMENTS)
        .map_err(StoreError::from)?;
    let start = document_key(account_id, DocumentId::from_bytes([0; 32]));
    let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
    let mut snapshots = Vec::new();
    for entry in documents
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (_, document_id) = decode_document_key(key.value())?;
        let stored = decode_stored_document(account_id, document_id, value.value())?;
        let descriptor = if let Some(body) = stored.descriptor.account {
            SyncDocumentDescriptor::account(body)
        } else {
            SyncDocumentDescriptor::relationship(stored.descriptor.relationship.ok_or(
                DocumentStoreError::Corrupt("stored document descriptor has no selected body"),
            )?)
        };
        snapshots.push(AccountViewDocumentReadSnapshot {
            document_id,
            descriptor,
            revision: stored.revision,
            heads: stored.heads,
            bytes: stored.bytes,
        });
        if snapshots.len() > hub_core::limits::ACCOUNT_DOCUMENT_FRONTIERS_ {
            return Err(DocumentStoreError::AccountDocumentQuotaExceeded);
        }
    }
    Ok(snapshots)
}

pub(crate) fn account_document_count<T>(
    account_id: AccountId,
    documents: &T,
) -> Result<usize, DocumentStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = document_key(account_id, DocumentId::from_bytes([0; 32]));
    let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
    let mut count = 0_usize;
    for entry in documents
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (_, document_id) = decode_document_key(key.value())?;
        let stored = decode_stored_document(account_id, document_id, value.value())?;
        if stored.descriptor.account.is_some() {
            count = count
                .checked_add(1)
                .ok_or(DocumentStoreError::AccountDocumentQuotaExceeded)?;
        }
    }
    Ok(count)
}

fn validate_peer_key(key: PeerSyncKey) -> Result<(), DocumentStoreError> {
    if key.peer_generation == 0 {
        return Err(DocumentStoreError::InvalidPeerSyncKey);
    }
    Ok(())
}

fn validate_peer_updates(
    account_id: AccountId,
    document_id: DocumentId,
    updates: &[PeerSyncStateUpdate],
) -> Result<(), DocumentStoreError> {
    if updates.len() > MAX_PEER_SYNC_STATES_PER_DOCUMENT {
        return Err(DocumentStoreError::PeerSyncStateQuotaExceeded);
    }
    for update in updates {
        validate_peer_key(update.key)?;
        if update.key.account_id != account_id || update.key.document_id != document_id {
            return Err(DocumentStoreError::PeerSyncScopeMismatch);
        }
        if update.bytes.len() > MAX_PEER_SYNC_STATE_BYTES {
            return Err(DocumentStoreError::PeerSyncStateTooLarge);
        }
    }
    if updates.windows(2).any(|pair| pair[0].key >= pair[1].key) {
        return Err(DocumentStoreError::PeerSyncUpdatesNotSortedUnique);
    }
    Ok(())
}

enum PeerStateWrite<'update> {
    Replace(&'update [PeerSyncStateUpdate]),
    MergeOne {
        update: &'update PeerSyncStateUpdate,
        expected_authority: &'update PeerCommitAuthority,
    },
}

impl PeerStateWrite<'_> {
    fn updates(&self) -> &[PeerSyncStateUpdate] {
        match self {
            Self::Replace(updates) => updates,
            Self::MergeOne { update, .. } => std::slice::from_ref(update),
        }
    }

    fn expected_authority(&self) -> Option<&PeerCommitAuthority> {
        match self {
            Self::Replace(_) => None,
            Self::MergeOne {
                expected_authority, ..
            } => Some(expected_authority),
        }
    }
}

fn validate_expected_governance_frontier(
    frontier: &[GovernanceOpId],
) -> Result<(), DocumentStoreError> {
    if frontier.len() > hub_core::limits::GOVERNANCE_HEADS_PARENTS
        || frontier.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(DocumentStoreError::InvalidGovernanceFrontier);
    }
    Ok(())
}

fn enforce_governance_frontier(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    expected: &[GovernanceOpId],
) -> Result<(), DocumentStoreError> {
    let actual = crate::governance::persisted_frontier_in_write(write, account_id)?;
    if actual != expected {
        return Err(DocumentStoreError::GovernanceFrontierConflict {
            expected: expected.to_vec(),
            actual,
        });
    }
    Ok(())
}

fn prepare_peer_updates(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    document_id: DocumentId,
    updates: &[PeerSyncStateUpdate],
) -> Result<Vec<PeerSyncStateSnapshot>, DocumentStoreError> {
    let states = write
        .open_table(schema::PEER_SYNC_STATES)
        .map_err(StoreError::from)?;
    let (start, end) = peer_state::document_range(account_id, document_id);
    let mut existing_count = 0_usize;
    for entry in states
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        entry.map_err(StoreError::from)?;
        existing_count = existing_count
            .checked_add(1)
            .ok_or(DocumentStoreError::PeerSyncStateQuotaExceeded)?;
    }
    if existing_count > MAX_PEER_SYNC_STATES_PER_DOCUMENT {
        return Err(DocumentStoreError::Corrupt(
            "peer sync state count exceeds quota",
        ));
    }
    let mut snapshots = Vec::with_capacity(updates.len());
    for update in updates {
        let encoded_key = peer_state::encode_key(update.key);
        let current = states
            .get(encoded_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let current_revision = current
            .as_deref()
            .map(|value| peer_state::decode_value(update.key, value).map(|state| state.revision))
            .transpose()?;
        if current_revision != update.expected_revision {
            return Err(DocumentStoreError::PeerSyncStateConflict {
                key: Box::new(update.key),
                expected: update.expected_revision,
                actual: current_revision,
            });
        }
        let revision = current_revision
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(DocumentStoreError::RevisionExhausted)?;
        snapshots.push(PeerSyncStateSnapshot {
            key: update.key,
            revision,
            bytes: update.bytes.clone(),
        });
    }
    Ok(snapshots)
}

fn prepare_merged_peer_update(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    document_id: DocumentId,
    update: &PeerSyncStateUpdate,
) -> Result<Vec<PeerSyncStateSnapshot>, DocumentStoreError> {
    let states = write
        .open_table(schema::PEER_SYNC_STATES)
        .map_err(StoreError::from)?;
    let (start, end) = peer_state::document_range(account_id, document_id);
    let mut merged = BTreeMap::new();
    for entry in states
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let key = peer_state::decode_key(key.value())?;
        let snapshot = peer_state::decode_value(key, value.value())?;
        if merged.insert(key, snapshot).is_some() {
            return Err(DocumentStoreError::Corrupt("duplicate peer sync state key"));
        }
        if merged.len() > MAX_PEER_SYNC_STATES_PER_DOCUMENT {
            return Err(DocumentStoreError::Corrupt(
                "peer sync state count exceeds quota",
            ));
        }
    }

    let current_revision = merged.get(&update.key).map(|state| state.revision);
    if current_revision != update.expected_revision {
        return Err(DocumentStoreError::PeerSyncStateConflict {
            key: Box::new(update.key),
            expected: update.expected_revision,
            actual: current_revision,
        });
    }
    if current_revision.is_none() && merged.len() == MAX_PEER_SYNC_STATES_PER_DOCUMENT {
        return Err(DocumentStoreError::PeerSyncStateQuotaExceeded);
    }
    let revision = current_revision
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(DocumentStoreError::RevisionExhausted)?;
    merged.insert(
        update.key,
        PeerSyncStateSnapshot {
            key: update.key,
            revision,
            bytes: update.bytes.clone(),
        },
    );
    Ok(merged.into_values().collect())
}

pub(crate) fn prepare_relationship_peer_merge_in_transaction(
    write: &redb::WriteTransaction,
    descriptor: &RelationshipDocumentDescriptor,
    expected_authority: &PeerCommitAuthority,
    update: &PeerSyncStateUpdate,
) -> Result<Vec<PeerSyncStateSnapshot>, DocumentStoreError> {
    enforce_governance_frontier(
        write,
        descriptor.account_id(),
        &expected_authority.governance_frontier,
    )?;
    validate_peer_updates(
        descriptor.account_id(),
        descriptor.document_id,
        std::slice::from_ref(update),
    )?;
    prepare_merged_peer_update(
        write,
        descriptor.account_id(),
        descriptor.document_id,
        update,
    )
}

fn remove_peer_states(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    document_id: DocumentId,
) -> Result<(), DocumentStoreError> {
    let mut states = write
        .open_table(schema::PEER_SYNC_STATES)
        .map_err(StoreError::from)?;
    let (start, end) = peer_state::document_range(account_id, document_id);
    let keys = states
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .map(|entry| {
            entry
                .map(|(key, _)| key.value().to_vec())
                .map_err(StoreError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if keys.len() > MAX_PEER_SYNC_STATES_PER_DOCUMENT {
        return Err(DocumentStoreError::Corrupt(
            "peer sync state count exceeds quota",
        ));
    }
    for key in keys {
        states.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    Ok(())
}

fn persist_peer_states(
    write: &redb::WriteTransaction,
    peer_states: &[PeerSyncStateSnapshot],
) -> Result<(), DocumentStoreError> {
    let mut states = write
        .open_table(schema::PEER_SYNC_STATES)
        .map_err(StoreError::from)?;
    for state in peer_states {
        let state_key = peer_state::encode_key(state.key);
        let encoded = peer_state::encode_value(state.revision, &state.bytes)?;
        states
            .insert(state_key.as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}

pub(crate) fn persist_prepared_peer_states_in_transaction(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    document_id: DocumentId,
    states: &[PeerSyncStateSnapshot],
) -> Result<(), DocumentStoreError> {
    remove_peer_states(write, account_id, document_id)?;
    persist_peer_states(write, states)
}

fn durable_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn validate_descriptor(descriptor: &DocumentDescriptor) -> Result<(), DocumentStoreError> {
    validate_id_body(&descriptor.id_body)?;
    let account_scope = derive_scope_id(&ScopeIdBody::account(descriptor.account_id))
        .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    if descriptor.id_body.scope_id != account_scope {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    let derived = derive_document_id(&descriptor.id_body)
        .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    if derived != descriptor.document_id {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    Ok(())
}

fn validate_relationship_descriptor(
    descriptor: &RelationshipDocumentDescriptor,
) -> Result<(), DocumentStoreError> {
    descriptor
        .id_body
        .validate_shape()
        .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    let derived = hub_core::document::derive_relationship_document_id(&descriptor.id_body)
        .map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    if derived != descriptor.document_id {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    Ok(())
}

fn validate_id_body(id_body: &DocumentIdBody) -> Result<(), DocumentStoreError> {
    encode_canonical_body(id_body).map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    if id_body.version != WireVersion::new() || id_body.generation == 0 {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    // P-ACCOUNT-LOG AL6: each rotation opens the next account-core generation.
    if id_body.document_kind == DocumentKind::ACCOUNT_CORE && id_body.partition != 0 {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    if id_body.document_kind == DocumentKind::ACTIVITY {
        let year = id_body.partition / 100;
        let month = id_body.partition % 100;
        if !(2000..=9999).contains(&year) || !(1..=12).contains(&month) {
            return Err(DocumentStoreError::InvalidDescriptor);
        }
    }
    Ok(())
}

/// Whether device sync carries the document. Activity documents hold only retired activity
/// operations (P-ACCOUNT-LOG AL2), which an account checkpoint lets every store prune, so they
/// are no longer synced; a store keeps its own until its checkpoint covers them.
fn is_synced(descriptor: &PersistedDocumentDescriptor) -> bool {
    descriptor
        .account
        .as_ref()
        .is_none_or(|body| body.document_kind != DocumentKind::ACTIVITY)
}

fn validate_heads(heads: &[DocumentHead]) -> Result<(), DocumentStoreError> {
    if heads.len() > MAX_DOCUMENT_HEADS {
        return Err(DocumentStoreError::TooManyHeads);
    }
    if heads.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(DocumentStoreError::HeadsNotSortedUnique);
    }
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

fn enforce_create_quotas(
    documents: &redb::Table<&[u8], &[u8]>,
    account_id: AccountId,
) -> Result<(), DocumentStoreError> {
    if documents.len().map_err(StoreError::from)? >= MAX_DOCUMENTS_TOTAL as u64 {
        return Err(DocumentStoreError::TotalDocumentQuotaExceeded);
    }
    let start = document_key(account_id, DocumentId::from_bytes([0; 32]));
    let end = document_key(account_id, DocumentId::from_bytes([0xff; 32]));
    let mut count = 0_usize;
    for entry in documents
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        entry.map_err(StoreError::from)?;
        count += 1;
        if count >= MAX_DOCUMENTS_PER_ACCOUNT {
            return Err(DocumentStoreError::AccountDocumentQuotaExceeded);
        }
    }
    Ok(())
}

fn encode_document(
    descriptor: &DocumentDescriptor,
    revision: u64,
    heads: &[DocumentHead],
    bytes: &[u8],
) -> Result<Vec<u8>, DocumentStoreError> {
    let persisted = PersistedDocumentDescriptor::account(descriptor.id_body.clone());
    encode_persisted_document(
        descriptor.account_id,
        descriptor.document_id,
        &persisted,
        revision,
        heads,
        bytes,
    )
}

fn encode_persisted_document(
    account_id: AccountId,
    document_id: DocumentId,
    persisted: &PersistedDocumentDescriptor,
    revision: u64,
    heads: &[DocumentHead],
    bytes: &[u8],
) -> Result<Vec<u8>, DocumentStoreError> {
    if persisted.derive_document_id().ok() != Some(document_id) {
        return Err(DocumentStoreError::InvalidDescriptor);
    }
    let descriptor_bytes =
        encode_canonical_body(persisted).map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    let descriptor_len =
        u16::try_from(descriptor_bytes.len()).map_err(|_| DocumentStoreError::InvalidDescriptor)?;
    let head_count = u16::try_from(heads.len()).map_err(|_| DocumentStoreError::TooManyHeads)?;
    let byte_len = u32::try_from(bytes.len()).map_err(|_| DocumentStoreError::DocumentTooLarge)?;
    let mut encoded = Vec::with_capacity(
        DOCUMENT_HEADER_BYTES + descriptor_bytes.len() + heads.len() * 32 + bytes.len(),
    );
    encoded.extend_from_slice(&DOCUMENT_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(account_id.as_bytes());
    encoded.extend_from_slice(document_id.as_bytes());
    encoded.extend_from_slice(&revision.to_be_bytes());
    encoded.extend_from_slice(&descriptor_len.to_be_bytes());
    encoded.extend_from_slice(&head_count.to_be_bytes());
    encoded.extend_from_slice(&byte_len.to_be_bytes());
    encoded.extend_from_slice(&descriptor_bytes);
    for head in heads {
        encoded.extend_from_slice(head);
    }
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

fn decode_document(
    key_account_id: AccountId,
    key_document_id: DocumentId,
    encoded: &[u8],
) -> Result<DocumentSnapshot, DocumentStoreError> {
    account_snapshot(decode_stored_document(
        key_account_id,
        key_document_id,
        encoded,
    )?)
}

fn decode_relationship_document(
    key_account_id: AccountId,
    key_document_id: DocumentId,
    encoded: &[u8],
) -> Result<RelationshipDocumentSnapshot, DocumentStoreError> {
    relationship_snapshot(decode_stored_document(
        key_account_id,
        key_document_id,
        encoded,
    )?)
}

fn decode_stored_document(
    key_account_id: AccountId,
    key_document_id: DocumentId,
    encoded: &[u8],
) -> Result<StoredDocumentSnapshot, DocumentStoreError> {
    let metadata = decode_stored_document_metadata(key_account_id, key_document_id, encoded)?;
    Ok(StoredDocumentSnapshot {
        account_id: metadata.account_id,
        document_id: metadata.document_id,
        descriptor: metadata.descriptor,
        revision: metadata.revision,
        heads: metadata.heads,
        bytes: encoded[metadata.payload_offset..].to_vec(),
    })
}

fn decode_stored_document_metadata(
    key_account_id: AccountId,
    key_document_id: DocumentId,
    encoded: &[u8],
) -> Result<StoredDocumentMetadata, DocumentStoreError> {
    if encoded.len() < DOCUMENT_HEADER_BYTES {
        return Err(DocumentStoreError::Corrupt("document value is truncated"));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("version")) != DOCUMENT_VALUE_VERSION {
        return Err(DocumentStoreError::Corrupt(
            "document value version is unsupported",
        ));
    }
    let account_id = AccountId::from_bytes(encoded[2..34].try_into().expect("account id"));
    let document_id = DocumentId::from_bytes(encoded[34..66].try_into().expect("document id"));
    let revision = u64::from_be_bytes(encoded[66..74].try_into().expect("revision"));
    let descriptor_len =
        u16::from_be_bytes(encoded[74..76].try_into().expect("descriptor len")) as usize;
    let head_count = u16::from_be_bytes(encoded[76..78].try_into().expect("head count")) as usize;
    let byte_len = u32::from_be_bytes(encoded[78..82].try_into().expect("byte len")) as usize;
    if account_id != key_account_id || document_id != key_document_id {
        return Err(DocumentStoreError::Corrupt(
            "document value identity mismatches key",
        ));
    }
    if revision == 0 || head_count > MAX_DOCUMENT_HEADS || byte_len > MAX_DOCUMENT_BYTES {
        return Err(DocumentStoreError::Corrupt(
            "document value bounds are invalid",
        ));
    }
    let heads_bytes = head_count
        .checked_mul(32)
        .ok_or(DocumentStoreError::Corrupt("document head length overflow"))?;
    let expected = DOCUMENT_HEADER_BYTES
        .checked_add(descriptor_len)
        .and_then(|len| len.checked_add(heads_bytes))
        .and_then(|len| len.checked_add(byte_len))
        .ok_or(DocumentStoreError::Corrupt(
            "document value length overflow",
        ))?;
    if encoded.len() != expected {
        return Err(DocumentStoreError::Corrupt(
            "document value length is invalid",
        ));
    }
    let descriptor_end = DOCUMENT_HEADER_BYTES + descriptor_len;
    let persisted = decode_canonical_body::<PersistedDocumentDescriptor>(
        &encoded[DOCUMENT_HEADER_BYTES..descriptor_end],
    )
    .map_err(|_| DocumentStoreError::Corrupt("document descriptor is invalid"))?;
    if persisted.derive_document_id().ok() != Some(document_id) {
        return Err(DocumentStoreError::Corrupt(
            "document descriptor binding is invalid",
        ));
    }
    match (&persisted.account, &persisted.relationship) {
        (Some(id_body), None) => validate_descriptor(&DocumentDescriptor {
            account_id,
            id_body: id_body.clone(),
            document_id,
        }),
        (None, Some(id_body)) if id_body.owner_account == account_id => {
            validate_relationship_descriptor(&RelationshipDocumentDescriptor {
                id_body: id_body.clone(),
                document_id,
            })
        }
        _ => Err(DocumentStoreError::InvalidDescriptor),
    }
    .map_err(|_| DocumentStoreError::Corrupt("document descriptor binding is invalid"))?;
    let heads_end = descriptor_end + heads_bytes;
    let heads = decode_heads(&encoded[descriptor_end..heads_end])?;
    Ok(StoredDocumentMetadata {
        account_id,
        document_id,
        descriptor: persisted,
        revision,
        heads,
        payload_offset: heads_end,
    })
}

fn sync_document_descriptor(
    persisted: PersistedDocumentDescriptor,
) -> Result<SyncDocumentDescriptor, DocumentStoreError> {
    if let Some(body) = persisted.account {
        Ok(SyncDocumentDescriptor::account(body))
    } else {
        Ok(SyncDocumentDescriptor::relationship(
            persisted.relationship.ok_or(DocumentStoreError::Corrupt(
                "stored document descriptor has no selected body",
            ))?,
        ))
    }
}

fn account_snapshot(
    stored: StoredDocumentSnapshot,
) -> Result<DocumentSnapshot, DocumentStoreError> {
    let id_body = stored
        .descriptor
        .account
        .ok_or(DocumentStoreError::DescriptorConflict)?;
    Ok(DocumentSnapshot {
        descriptor: DocumentDescriptor {
            account_id: stored.account_id,
            id_body,
            document_id: stored.document_id,
        },
        revision: stored.revision,
        heads: stored.heads,
        bytes: stored.bytes,
    })
}

fn relationship_snapshot(
    stored: StoredDocumentSnapshot,
) -> Result<RelationshipDocumentSnapshot, DocumentStoreError> {
    let id_body = stored
        .descriptor
        .relationship
        .ok_or(DocumentStoreError::DescriptorConflict)?;
    Ok(RelationshipDocumentSnapshot {
        descriptor: RelationshipDocumentDescriptor {
            id_body,
            document_id: stored.document_id,
        },
        revision: stored.revision,
        heads: stored.heads,
        bytes: stored.bytes,
    })
}

#[allow(clippy::too_many_arguments)]
fn encode_checkpoint(
    account_id: AccountId,
    document_id: DocumentId,
    checkpoint_revision: u64,
    document_revision: u64,
    heads: &[DocumentHead],
    kind: CheckpointKind,
    bytes: &[u8],
) -> Result<Vec<u8>, DocumentStoreError> {
    let head_count = u16::try_from(heads.len()).map_err(|_| DocumentStoreError::TooManyHeads)?;
    let byte_len =
        u32::try_from(bytes.len()).map_err(|_| DocumentStoreError::CheckpointTooLarge)?;
    let mut encoded = Vec::with_capacity(CHECKPOINT_HEADER_BYTES + heads.len() * 32 + bytes.len());
    encoded.extend_from_slice(&CHECKPOINT_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(account_id.as_bytes());
    encoded.extend_from_slice(document_id.as_bytes());
    encoded.extend_from_slice(&checkpoint_revision.to_be_bytes());
    encoded.extend_from_slice(&document_revision.to_be_bytes());
    encoded.extend_from_slice(&(kind as u16).to_be_bytes());
    encoded.extend_from_slice(&head_count.to_be_bytes());
    encoded.extend_from_slice(&byte_len.to_be_bytes());
    for head in heads {
        encoded.extend_from_slice(head);
    }
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

fn decode_checkpoint(
    key_account_id: AccountId,
    key_document_id: DocumentId,
    encoded: &[u8],
) -> Result<CheckpointSnapshot, DocumentStoreError> {
    if encoded.len() < CHECKPOINT_HEADER_BYTES {
        return Err(DocumentStoreError::Corrupt("checkpoint value is truncated"));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("version")) != CHECKPOINT_VALUE_VERSION {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value version is unsupported",
        ));
    }
    let account_id = AccountId::from_bytes(encoded[2..34].try_into().expect("account id"));
    let document_id = DocumentId::from_bytes(encoded[34..66].try_into().expect("document id"));
    let checkpoint_revision =
        u64::from_be_bytes(encoded[66..74].try_into().expect("checkpoint revision"));
    let document_revision =
        u64::from_be_bytes(encoded[74..82].try_into().expect("document revision"));
    let kind = CheckpointKind::try_from(u16::from_be_bytes(
        encoded[82..84].try_into().expect("kind"),
    ))?;
    let head_count = u16::from_be_bytes(encoded[84..86].try_into().expect("head count")) as usize;
    let byte_len = u32::from_be_bytes(encoded[86..90].try_into().expect("byte len")) as usize;
    if account_id != key_account_id || document_id != key_document_id {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value identity mismatches key",
        ));
    }
    if checkpoint_revision == 0
        || document_revision == 0
        || head_count > MAX_DOCUMENT_HEADS
        || byte_len > MAX_CHECKPOINT_BYTES
    {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value bounds are invalid",
        ));
    }
    let heads_bytes = head_count
        .checked_mul(32)
        .ok_or(DocumentStoreError::Corrupt(
            "checkpoint head length overflow",
        ))?;
    let expected = CHECKPOINT_HEADER_BYTES
        .checked_add(heads_bytes)
        .and_then(|len| len.checked_add(byte_len))
        .ok_or(DocumentStoreError::Corrupt(
            "checkpoint value length overflow",
        ))?;
    if encoded.len() != expected {
        return Err(DocumentStoreError::Corrupt(
            "checkpoint value length is invalid",
        ));
    }
    let heads_end = CHECKPOINT_HEADER_BYTES + heads_bytes;
    let heads = decode_heads(&encoded[CHECKPOINT_HEADER_BYTES..heads_end])?;
    Ok(CheckpointSnapshot {
        account_id,
        document_id,
        checkpoint_revision,
        document_revision,
        heads,
        kind,
        bytes: encoded[heads_end..].to_vec(),
    })
}

fn decode_heads(encoded: &[u8]) -> Result<Vec<DocumentHead>, DocumentStoreError> {
    let heads = encoded
        .chunks_exact(32)
        .map(|head| head.try_into().expect("fixed head chunk"))
        .collect::<Vec<_>>();
    validate_heads(&heads)
        .map_err(|_| DocumentStoreError::Corrupt("document heads are not sorted and unique"))?;
    Ok(heads)
}

fn document_key(account_id: AccountId, document_id: DocumentId) -> [u8; DOCUMENT_KEY_BYTES] {
    let mut key = [0_u8; DOCUMENT_KEY_BYTES];
    key[..32].copy_from_slice(account_id.as_bytes());
    key[32..].copy_from_slice(document_id.as_bytes());
    key
}

fn decode_document_key(key: &[u8]) -> Result<(AccountId, DocumentId), DocumentStoreError> {
    if key.len() != DOCUMENT_KEY_BYTES {
        return Err(DocumentStoreError::Corrupt(
            "document key length is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..32].try_into().expect("account id")),
        DocumentId::from_bytes(key[32..].try_into().expect("document id")),
    ))
}

fn map_audit_error(_: DocumentStoreError) -> StoreError {
    StoreError::Corrupt("document registry audit failed")
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentStoreError {
    #[error(
        "explicit origin preparation exceeded temporary technical guard; original document was preserved"
    )]
    OriginDescriptorQuotaExceeded,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Governance(#[from] crate::governance::GovernanceStoreError),
    #[error("document descriptor is invalid")]
    InvalidDescriptor,
    #[error("stored descriptor conflicts with requested descriptor")]
    DescriptorConflict,
    #[error("relationship document requires a matching materialized peer reservation")]
    RelationshipReservationUnavailable,
    #[error("document does not exist")]
    DocumentNotFound,
    #[error("document bytes exceed local limit")]
    DocumentTooLarge,
    #[error("checkpoint bytes exceed local limit")]
    CheckpointTooLarge,
    #[error("peer sync state bytes exceed local limit")]
    PeerSyncStateTooLarge,
    #[error("peer sync key is invalid")]
    InvalidPeerSyncKey,
    #[error("peer sync state does not match document scope")]
    PeerSyncScopeMismatch,
    #[error("peer sync updates must be strictly sorted and unique")]
    PeerSyncUpdatesNotSortedUnique,
    #[error("peer sync state count exceeds document limit")]
    PeerSyncStateQuotaExceeded,
    #[error("expected governance frontier must be bounded, sorted, and unique")]
    InvalidGovernanceFrontier,
    #[error("document head count exceeds local limit")]
    TooManyHeads,
    #[error("document heads must be strictly sorted and unique")]
    HeadsNotSortedUnique,
    #[error("account document count exceeds local limit")]
    AccountDocumentQuotaExceeded,
    #[error("total document count exceeds local limit")]
    TotalDocumentQuotaExceeded,
    #[error("document page request is invalid")]
    InvalidPageRequest,
    #[error("document continuation cursor does not exist for this account")]
    InvalidPageCursor,
    #[error("document revision exhausted")]
    RevisionExhausted,
    #[error("document CAS conflict: expected {expected:?}, found {actual:?}")]
    DocumentConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("document revision conflict: expected {expected}, found {actual}")]
    DocumentRevisionConflict { expected: u64, actual: u64 },
    #[error("document heads do not match checkpoint binding")]
    DocumentHeadsConflict,
    #[error("checkpoint CAS conflict: expected {expected:?}, found {actual:?}")]
    CheckpointConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("peer sync state CAS conflict for {key:?}: expected {expected:?}, found {actual:?}")]
    PeerSyncStateConflict {
        key: Box<PeerSyncKey>,
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("governance frontier changed: expected {expected:?}, found {actual:?}")]
    GovernanceFrontierConflict {
        expected: Vec<GovernanceOpId>,
        actual: Vec<GovernanceOpId>,
    },
    #[error("document repository is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_checkpoint_exists(store: &Store, account_id: AccountId) -> bool {
        let read = store.database().begin_read().unwrap();
        read.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .get(account_id.as_bytes().as_slice())
            .unwrap()
            .is_some()
    }

    fn insert_raw_checkpoint(store: &Store, account_id: AccountId) {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .insert(
                account_id.as_bytes().as_slice(),
                b"test-checkpoint".as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }

    fn account_descriptor(account_id: AccountId, kind: DocumentKind) -> DocumentDescriptor {
        DocumentDescriptor::new(
            account_id,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                document_kind: kind,
                partition: u32::from(kind != DocumentKind::ACCOUNT_CORE),
                generation: 1,
            },
        )
        .unwrap()
    }

    #[test]
    fn schema107_upgrade_preserves_existing_document_without_startup_backfill() {
        let temp = tempfile::tempdir().unwrap();
        let account = AccountId::from_bytes([73; 32]);
        let descriptor;
        {
            let store = Store::open(Some(temp.path())).unwrap();
            descriptor = account_descriptor(account, DocumentKind::ACCOUNT_CORE);
            store
                .documents()
                .compare_and_replace(&descriptor, None, &[], b"legacy kept")
                .unwrap();
            let write = store.database().begin_write().unwrap();
            crate::schema_init::rewind_in_write(&write, 106);
            write.commit().unwrap();
        }
        let upgraded = Store::open(Some(temp.path())).expect("schema106 must migrate in place");
        let evidence = upgraded
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        assert!(
            evidence.origin_descriptors().is_empty(),
            "migration must not walk history"
        );
        assert_eq!(evidence.documents().len(), 1);
        assert_eq!(
            upgraded
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .unwrap()
                .bytes,
            b"legacy kept"
        );
    }

    #[test]
    fn origin_guard_refuses_preparation_without_limiting_legacy_writes() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([72; 32]);
        let descriptor = account_descriptor(account, DocumentKind::ACCOUNT_CORE);
        let held = store
            .documents()
            .compare_and_replace(&descriptor, None, &[], b"must remain")
            .unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)
                .unwrap();
            table
                .remove(document_key(account, descriptor.document_id).as_slice())
                .unwrap();
            for index in 0_u32..4_096 {
                let mut bytes = [0_u8; 32];
                bytes[..4].copy_from_slice(&index.to_be_bytes());
                bytes[31] = 1;
                let other = AccountId::from_bytes(bytes);
                let origin = account_descriptor(other, DocumentKind::ACCOUNT_CORE);
                table
                    .insert(
                        document_key(other, origin.document_id).as_slice(),
                        encode_canonical_body(&origin.id_body).unwrap().as_slice(),
                    )
                    .unwrap();
            }
        }
        write.commit().unwrap();
        let before = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        assert!(matches!(
            store.documents().retain_origin_descriptor(&held),
            Err(DocumentStoreError::OriginDescriptorQuotaExceeded)
        ));
        assert_eq!(
            store
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .unwrap(),
            held
        );
        assert_eq!(
            store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap()
                .evidence_token(),
            before.evidence_token()
        );
        // Technical origin capacity must never introduce a new legacy lifetime limit.
        let replaced = store
            .documents()
            .compare_and_replace(
                &descriptor,
                Some(held.revision),
                &[],
                b"legacy update remains allowed",
            )
            .unwrap();
        store
            .documents()
            .detach(account, descriptor.document_id, replaced.revision)
            .unwrap();
    }

    #[test]
    fn explicitly_retained_descriptor_survives_detach_restart() {
        let temp = tempfile::tempdir().unwrap();
        let account = AccountId::from_bytes([76; 32]);
        let descriptor;
        {
            let store = Store::open(Some(temp.path())).unwrap();
            descriptor = account_descriptor(account, DocumentKind::ACCOUNT_CORE);
            store
                .documents()
                .compare_and_replace(&descriptor, None, &[], b"original signed bytes")
                .unwrap();
            let before = store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap();
            assert!(before.origin_descriptors().is_empty());
            assert_eq!(before.documents().len(), 1);
            let held = store
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .unwrap();
            store.documents().retain_origin_descriptor(&held).unwrap();
            store
                .documents()
                .detach(account, descriptor.document_id, held.revision)
                .unwrap();
            let after = store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap();
            assert_ne!(after.evidence_token(), before.evidence_token());
            assert_eq!(after.origin_descriptors(), &[descriptor.id_body.clone()]);
            assert!(after.documents().is_empty());
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let read = reopened.database().begin_read().unwrap();
        assert_eq!(
            origins::snapshot_in_read(&read, account).unwrap(),
            vec![descriptor.id_body.clone()]
        );
        assert!(
            reopened
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .is_none()
        );
        let bytes = encode_canonical_body(&descriptor.id_body).unwrap();
        assert!(
            origins::snapshot_in_read(&read, AccountId::from_bytes([75; 32]))
                .unwrap()
                .is_empty()
        );
        drop(read);
        // Metadata never makes missing bytes available as signed evidence.
        assert_eq!(
            decode_canonical_body::<DocumentIdBody>(&bytes).unwrap(),
            descriptor.id_body
        );
    }

    #[test]
    fn origin_insertion_is_idempotent_and_rollback_keeps_revision_and_document() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([74; 32]);
        let descriptor = account_descriptor(account, DocumentKind::ACCOUNT_CORE);
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], b"kept")
            .unwrap();
        let key = document_key(account, descriptor.document_id);
        let before = store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        let write = store.database().begin_write().unwrap();
        let encoded = write
            .open_table(schema::DOCUMENTS)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        origins::retain_from_encoded_in_write(&write, account, key.as_slice(), &encoded).unwrap();
        let changed = crate::account_evidence::revision_in_write(&write, account).unwrap();
        assert_eq!(
            changed,
            crate::account_evidence::revision_in_read(
                &store.database().begin_read().unwrap(),
                account
            )
            .unwrap()
                + 1
        );
        assert!(matches!(
            crate::account_view::check_prepared_account_evidence_in_write(
                &write,
                before.prepared_account_cas().unwrap()
            ),
            Err(crate::AccountViewCheckpointStoreError::CandidateChanged)
        ));
        origins::retain_from_encoded_in_write(&write, account, key.as_slice(), &encoded).unwrap();
        assert_eq!(
            crate::account_evidence::revision_in_write(&write, account).unwrap(),
            changed
        );
        write.abort().unwrap();
        assert_eq!(
            store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap()
                .evidence_token(),
            before.evidence_token()
        );
        assert_eq!(
            store
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .unwrap()
                .bytes,
            b"kept"
        );
    }

    #[test]
    fn every_account_document_commit_invalidates_checkpoint_and_failed_cas_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([78; 32]);
        let core = account_descriptor(account, DocumentKind::ACCOUNT_CORE);
        let note = account_descriptor(account, DocumentKind::NOTE);

        insert_raw_checkpoint(&store, account);
        store
            .documents()
            .compare_and_replace(&note, None, &[], b"note")
            .unwrap();
        assert!(!raw_checkpoint_exists(&store, account));

        insert_raw_checkpoint(&store, account);
        assert!(matches!(
            store
                .documents()
                .compare_and_replace(&core, Some(1), &[], b"unchanged"),
            Err(DocumentStoreError::DocumentConflict { .. })
        ));
        assert!(raw_checkpoint_exists(&store, account));

        store
            .documents()
            .compare_and_replace(&core, None, &[], b"changed-core")
            .unwrap();
        assert!(!raw_checkpoint_exists(&store, account));
    }

    #[test]
    fn document_account_state_tracks_insert_replace_remove_and_restart() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([79; 32]);
        let note = account_descriptor(account, DocumentKind::NOTE);

        store
            .documents()
            .compare_and_replace(&note, None, &[], b"first")
            .unwrap();
        let read = store.database().begin_read().unwrap();
        let inserted = account_state::raw_in_read(&read, account).unwrap().unwrap();
        drop(read);

        store
            .documents()
            .compare_and_replace(&note, Some(1), &[], b"second")
            .unwrap();
        let read = store.database().begin_read().unwrap();
        let replaced = account_state::raw_in_read(&read, account).unwrap().unwrap();
        drop(read);
        assert_ne!(inserted, replaced);

        store
            .documents()
            .detach(account, note.document_id, 2)
            .unwrap();
        let read = store.database().begin_read().unwrap();
        let removed = account_state::raw_in_read(&read, account).unwrap().unwrap();
        drop(read);
        assert_ne!(replaced, removed);

        drop(store);
        Store::open(Some(temp.path())).unwrap();
    }

    #[test]
    fn document_account_state_tracks_transactional_create() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([73; 32]);
        let note = account_descriptor(account, DocumentKind::NOTE);
        let write = store.database().begin_write().unwrap();
        create_document_in_transaction(&write, &note, &[], b"transactional").unwrap();
        write.commit().unwrap();

        let read = store.database().begin_read().unwrap();
        let (revision, records, stored_bytes, commitment) =
            account_state::decoded_in_read(&read, account)
                .unwrap()
                .unwrap();
        assert_eq!((revision, records), (1, 1));
        assert!(stored_bytes > b"transactional".len() as u64);
        assert_ne!(commitment, [0; 32]);
        drop(read);
        drop(store);
        Store::open(Some(temp.path())).unwrap();
    }

    #[test]
    fn document_account_state_tracks_relationship_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([74; 32]);
        let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: account,
            peer_account: AccountId::from_bytes([75; 32]),
            generation: 1,
        })
        .unwrap();

        let write = store.database().begin_write().unwrap();
        replace_relationship_document_in_transaction(&write, &descriptor, None, &[], b"first")
            .unwrap();
        write.commit().unwrap();
        let read = store.database().begin_read().unwrap();
        let first = account_state::decoded_in_read(&read, account)
            .unwrap()
            .unwrap();
        drop(read);

        let write = store.database().begin_write().unwrap();
        replace_relationship_document_in_transaction(&write, &descriptor, Some(1), &[], b"second")
            .unwrap();
        write.commit().unwrap();
        let read = store.database().begin_read().unwrap();
        let second = account_state::decoded_in_read(&read, account)
            .unwrap()
            .unwrap();
        assert_eq!((first.0, first.1), (1, 1));
        assert_eq!((second.0, second.1), (2, 1));
        assert_ne!((first.2, first.3), (second.2, second.3));
    }

    #[test]
    fn document_account_state_tracks_detach() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([76; 32]);
        let activity = DocumentDescriptor::new(
            account,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
                document_kind: DocumentKind::ACTIVITY,
                partition: 200_001,
                generation: 1,
            },
        )
        .unwrap();
        store
            .documents()
            .compare_and_replace(&activity, None, &[], b"activity")
            .unwrap();
        let read = store.database().begin_read().unwrap();
        let before = account_state::decoded_in_read(&read, account)
            .unwrap()
            .unwrap();
        drop(read);

        store
            .documents()
            .detach(account, activity.document_id, 1)
            .unwrap();

        let read = store.database().begin_read().unwrap();
        let after = account_state::decoded_in_read(&read, account)
            .unwrap()
            .unwrap();
        assert_eq!((before.0, before.1), (1, 1));
        assert_eq!((after.0, after.1, after.2, after.3), (2, 0, 0, [0; 32]));
        drop(read);
        drop(store);
        Store::open(Some(temp.path())).unwrap();
    }

    #[test]
    fn startup_rejects_malformed_document_account_state_before_decode() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([80; 32]);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::DOCUMENT_ACCOUNT_STATE)
            .unwrap()
            .insert(account.as_bytes().as_slice(), vec![0; 4_096].as_slice())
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
    fn relationship_document_codec_round_trips_and_rejects_account_reads() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account_id = AccountId::from_bytes([91; 32]);
        let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: account_id,
            peer_account: AccountId::from_bytes([92; 32]),
            generation: 1,
        })
        .unwrap();
        let mut below = None;
        let mut above = None;
        for partition in 1..=10_000 {
            let candidate = DocumentDescriptor::new(
                account_id,
                DocumentIdBody {
                    version: WireVersion::new(),
                    scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                    document_kind: DocumentKind::NOTE,
                    partition,
                    generation: 1,
                },
            )
            .unwrap();
            if candidate.document_id < descriptor.document_id && below.is_none() {
                below = Some(candidate);
            } else if candidate.document_id > descriptor.document_id && above.is_none() {
                above = Some(candidate);
            }
            if below.is_some() && above.is_some() {
                break;
            }
        }
        let mut accounts = [below.unwrap(), above.unwrap()];
        accounts.sort_by_key(|account| account.document_id);
        assert!(
            accounts[0].document_id < descriptor.document_id
                && descriptor.document_id < accounts[1].document_id
        );
        for account in &accounts {
            store
                .documents()
                .compare_and_replace(account, None, &[], b"account")
                .unwrap();
        }
        let mut write = store.database().begin_write().unwrap();
        durable_write(&mut write).unwrap();
        let expected = replace_relationship_document_in_transaction(
            &write,
            &descriptor,
            None,
            &[[7; 32]],
            b"relationship-automerge",
        )
        .unwrap();
        write.commit().unwrap();

        assert_eq!(
            store.documents().get_relationship(&descriptor).unwrap(),
            Some(expected)
        );
        assert!(matches!(
            store
                .documents()
                .get(descriptor.account_id(), descriptor.document_id),
            Err(DocumentStoreError::DescriptorConflict)
        ));
        let first = store.documents().list_page(account_id, None, 1).unwrap();
        assert_eq!(first.documents.len(), 1);
        let second = store
            .documents()
            .list_page(account_id, first.next_document_id, 1)
            .unwrap();
        assert_eq!(second.documents.len(), 1);
        assert_eq!(first.documents[0].descriptor, accounts[0]);
        assert_eq!(second.documents[0].descriptor, accounts[1]);
        assert!(second.next_document_id.is_none());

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
    fn catalog_page_atomically_lists_account_and_relationship_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account_id = AccountId::from_bytes([101; 32]);
        let relationship = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: account_id,
            peer_account: AccountId::from_bytes([102; 32]),
            generation: 1,
        })
        .unwrap();
        let mut below = None;
        let mut above = None;
        for partition in 1..=10_000 {
            let candidate = DocumentDescriptor::new(
                account_id,
                DocumentIdBody {
                    version: WireVersion::new(),
                    scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                    document_kind: DocumentKind::NOTE,
                    partition,
                    generation: 1,
                },
            )
            .unwrap();
            if candidate.document_id < relationship.document_id && below.is_none() {
                below = Some(candidate);
            } else if candidate.document_id > relationship.document_id && above.is_none() {
                above = Some(candidate);
            }
            if below.is_some() && above.is_some() {
                break;
            }
        }
        let mut accounts = [below.unwrap(), above.unwrap()];
        accounts.sort_by_key(|descriptor| descriptor.document_id);
        assert!(
            accounts[0].document_id < relationship.document_id
                && relationship.document_id < accounts[1].document_id
        );

        let first_account = store
            .documents()
            .compare_and_replace(&accounts[0], None, &[[11; 32]], b"first-account")
            .unwrap();
        store
            .documents()
            .compare_and_replace(&accounts[1], None, &[[21; 32]], b"second-account-1")
            .unwrap();
        let second_account = store
            .documents()
            .compare_and_replace(
                &accounts[1],
                Some(1),
                &[[22; 32], [23; 32]],
                b"second-account-2",
            )
            .unwrap();

        let relationship_first = {
            let mut write = store.database().begin_write().unwrap();
            durable_write(&mut write).unwrap();
            let snapshot = replace_relationship_document_in_transaction(
                &write,
                &relationship,
                None,
                &[[31; 32]],
                b"relationship-1",
            )
            .unwrap();
            write.commit().unwrap();
            snapshot
        };
        let relationship_second = {
            let mut write = store.database().begin_write().unwrap();
            durable_write(&mut write).unwrap();
            let snapshot = replace_relationship_document_in_transaction(
                &write,
                &relationship,
                Some(relationship_first.revision),
                &[[32; 32]],
                b"relationship-2",
            )
            .unwrap();
            write.commit().unwrap();
            snapshot
        };

        let expected = [
            DocumentCatalogEntry {
                document_id: first_account.descriptor.document_id,
                descriptor: SyncDocumentDescriptor::account(
                    first_account.descriptor.id_body.clone(),
                ),
                revision: first_account.revision,
                heads: first_account.heads.clone(),
            },
            DocumentCatalogEntry {
                document_id: relationship_second.descriptor.document_id,
                descriptor: SyncDocumentDescriptor::relationship(
                    relationship_second.descriptor.id_body.clone(),
                ),
                revision: relationship_second.revision,
                heads: relationship_second.heads.clone(),
            },
            DocumentCatalogEntry {
                document_id: second_account.descriptor.document_id,
                descriptor: SyncDocumentDescriptor::account(
                    second_account.descriptor.id_body.clone(),
                ),
                revision: second_account.revision,
                heads: second_account.heads.clone(),
            },
        ];
        let first = store.documents().catalog_page(account_id, None, 2).unwrap();
        assert_eq!(first.documents, expected[..2]);
        assert_eq!(first.next_document_id, Some(relationship.document_id));
        let second = store
            .documents()
            .catalog_page(account_id, first.next_document_id, 2)
            .unwrap();
        assert_eq!(second.documents, expected[2..]);
        assert_eq!(second.next_document_id, None);

        let foreign_account = AccountId::from_bytes([103; 32]);
        let foreign = DocumentDescriptor::new(
            foreign_account,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(foreign_account)).unwrap(),
                document_kind: DocumentKind::NOTE,
                partition: 1,
                generation: 1,
            },
        )
        .unwrap();
        store
            .documents()
            .compare_and_replace(&foreign, None, &[], b"foreign")
            .unwrap();
        assert!(matches!(
            store
                .documents()
                .catalog_page(account_id, Some(foreign.document_id), 1),
            Err(DocumentStoreError::InvalidPageCursor)
        ));
        assert!(matches!(
            store.documents().catalog_page(account_id, None, 0),
            Err(DocumentStoreError::InvalidPageRequest)
        ));
        assert!(matches!(
            store
                .documents()
                .catalog_page(account_id, None, MAX_DOCUMENT_PAGE_RECORDS + 1,),
            Err(DocumentStoreError::InvalidPageRequest)
        ));
    }

    #[test]
    fn metadata_decoder_preserves_full_decoder_corruption_checks() {
        let descriptor = DocumentDescriptor::new(
            AccountId::from_bytes([111; 32]),
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(AccountId::from_bytes([111; 32])))
                    .unwrap(),
                document_kind: DocumentKind::NOTE,
                partition: 1,
                generation: 1,
            },
        )
        .unwrap();
        let valid = encode_document(&descriptor, 1, &[[1; 32], [2; 32]], b"payload").unwrap();
        let mut corruptions = vec![valid[..DOCUMENT_HEADER_BYTES - 1].to_vec()];

        let mut wrong_identity = valid.clone();
        wrong_identity[2] ^= 1;
        corruptions.push(wrong_identity);

        let mut wrong_length = valid.clone();
        let payload_len = u32::from_be_bytes(wrong_length[78..82].try_into().unwrap());
        wrong_length[78..82].copy_from_slice(&payload_len.saturating_add(1).to_be_bytes());
        corruptions.push(wrong_length);

        let mut invalid_descriptor = valid.clone();
        invalid_descriptor[DOCUMENT_HEADER_BYTES] ^= 0xff;
        corruptions.push(invalid_descriptor);

        corruptions.push(encode_document(&descriptor, 1, &[[2; 32], [1; 32]], b"payload").unwrap());

        for encoded in corruptions {
            assert!(
                decode_stored_document_metadata(
                    descriptor.account_id,
                    descriptor.document_id,
                    &encoded,
                )
                .is_err()
            );
            assert!(
                decode_stored_document(descriptor.account_id, descriptor.document_id, &encoded,)
                    .is_err()
            );
        }
    }

    #[test]
    fn relationship_peer_state_commits_with_materialized_reservation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: AccountId::from_bytes([81; 32]),
            peer_account: AccountId::from_bytes([82; 32]),
            generation: 1,
        })
        .unwrap();
        let write = store.database().begin_write().unwrap();
        crate::relationship::reservation::install_materialized_for_test(
            &write,
            &descriptor.id_body,
        );
        write.commit().unwrap();
        let peer_key = PeerSyncKey::new(
            descriptor.account_id(),
            descriptor.document_id,
            hub_core::ids::DeviceId::from_bytes([83; 32]),
            1,
        )
        .unwrap();
        let commit = store
            .documents()
            .compare_and_replace_relationship_peer_states(
                &descriptor,
                None,
                &[[84; 32]],
                b"relationship-automerge",
                PeerStateWrite::Replace(&[PeerSyncStateUpdate {
                    key: peer_key,
                    expected_revision: None,
                    bytes: vec![85],
                }]),
            )
            .unwrap();
        assert_eq!(commit.document.revision, 1);
        let loaded = store
            .documents()
            .get_relationship_with_peer_sync_state(&descriptor, peer_key)
            .unwrap();
        assert_eq!(loaded.document.unwrap(), commit.document);
        assert_eq!(loaded.peer_state.unwrap(), commit.peer_states[0]);
    }

    #[test]
    fn relationship_replacement_invalidates_checkpoint_but_failed_cas_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([86; 32]);
        let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: account,
            peer_account: AccountId::from_bytes([87; 32]),
            generation: 1,
        })
        .unwrap();
        let write = store.database().begin_write().unwrap();
        crate::relationship::reservation::install_materialized_for_test(
            &write,
            &descriptor.id_body,
        );
        write.commit().unwrap();

        insert_raw_checkpoint(&store, account);
        store
            .documents()
            .compare_and_replace_relationship_peer_states(
                &descriptor,
                None,
                &[[88; 32]],
                b"relationship-changed",
                PeerStateWrite::Replace(&[]),
            )
            .unwrap();
        assert!(!raw_checkpoint_exists(&store, account));

        insert_raw_checkpoint(&store, account);
        assert!(matches!(
            store
                .documents()
                .compare_and_replace_relationship_peer_states(
                    &descriptor,
                    Some(99),
                    &[[89; 32]],
                    b"relationship-rejected",
                    PeerStateWrite::Replace(&[]),
                ),
            Err(DocumentStoreError::DocumentConflict { .. })
        ));
        assert!(raw_checkpoint_exists(&store, account));
    }
}
