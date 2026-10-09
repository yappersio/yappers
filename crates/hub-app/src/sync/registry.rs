use automerge::ChangeHash;
use hub_store::{
    DocumentDescriptor, DocumentHead, DocumentRepository, DocumentStoreError, PeerSyncKey,
    PeerSyncStateSnapshot, PeerSyncStateUpdate, Store,
};

use super::{
    AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, SignedOpDocument,
};

pub struct DocumentRegistry<'store> {
    repository: DocumentRepository<'store>,
    cache: Option<&'store super::VerifiedDocumentCache>,
}

impl<'store> DocumentRegistry<'store> {
    pub(super) fn peer_state_from_cache(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
    ) -> Result<Option<Option<PeerSyncStateSnapshot>>, DocumentRegistryError> {
        let Some(cache) = self.cache.filter(|cache| cache.enabled()) else {
            return Ok(None);
        };
        let (summary, peer_state) = self.repository.summary_with_peer_sync_state(
            descriptor.account_id,
            descriptor.document_id,
            peer_key,
        )?;
        let Some(summary) = summary else {
            return Ok(None);
        };
        if summary.descriptor != to_store_descriptor(descriptor)? {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        Ok(cache
            .with_document(&summary, actor, limits, |_| ())
            .map(|()| peer_state))
    }
    pub(super) fn receive_state_only_from_cache(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
        state: &mut automerge::sync::State,
        message: &automerge::sync::Message,
    ) -> Result<
        Option<(
            hub_store::DocumentSummary,
            Option<PeerSyncStateSnapshot>,
            super::DocumentMetrics,
        )>,
        DocumentRegistryError,
    > {
        if !message.changes.is_empty() {
            return Ok(None);
        }
        let Some(cache) = self.cache.filter(|cache| cache.enabled()) else {
            return Ok(None);
        };
        let (summary, peer_state) = self.repository.summary_with_peer_sync_state(
            descriptor.account_id,
            descriptor.document_id,
            peer_key,
        )?;
        let Some(summary) = summary else {
            return Ok(None);
        };
        if summary.descriptor != to_store_descriptor(descriptor)? {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let Some(result) = cache.with_document(&summary, actor, limits, |document| {
            document.receive_sync_message(state, message.clone(), true)
        }) else {
            return Ok(None);
        };
        let received = result.map_err(|error| DocumentRegistryError::Document(*error.error))?;
        Ok(Some((summary, peer_state, received.metrics)))
    }
    pub(super) fn commit_cached_peer_state(
        &self,
        summary: &hub_store::DocumentSummary,
        authority: &hub_store::PeerCommitAuthority,
        update: &PeerSyncStateUpdate,
    ) -> Result<PeerSyncStateSnapshot, DocumentRegistryError> {
        Ok(self
            .repository
            .commit_peer_state_only_summary(summary, authority, update)?)
    }
    pub(super) fn generate_from_cache(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
        state: &mut automerge::sync::State,
    ) -> Result<
        Option<(
            Option<automerge::sync::Message>,
            Option<PeerSyncStateSnapshot>,
        )>,
        DocumentRegistryError,
    > {
        let Some(cache) = self.cache.filter(|cache| cache.enabled()) else {
            return Ok(None);
        };
        let (summary, peer_state) = self.repository.summary_with_peer_sync_state(
            descriptor.account_id,
            descriptor.document_id,
            peer_key,
        )?;
        let Some(summary) = summary else {
            if peer_state.is_some() {
                return Err(DocumentRegistryError::PeerStateWithoutDocument);
            }
            return Ok(None);
        };
        if summary.descriptor != to_store_descriptor(descriptor)? {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        Ok(cache
            .with_document(&summary, actor, limits, |document| {
                document.generate_sync_message(state)
            })
            .map(|message| (message, peer_state)))
    }
    #[must_use]
    pub fn new(store: &'store Store) -> Self {
        Self {
            repository: store.documents(),
            cache: None,
        }
    }

    pub(crate) fn cached(
        store: &'store Store,
        cache: &'store super::VerifiedDocumentCache,
    ) -> Self {
        Self {
            repository: store.documents(),
            cache: Some(cache),
        }
    }

    pub fn load_or_create(
        &self,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<PersistedSignedOpDocument, DocumentRegistryError> {
        let stored_descriptor = to_store_descriptor(&descriptor)?;
        let Some(snapshot) = self
            .repository
            .get(descriptor.account_id, descriptor.document_id)?
        else {
            return Ok(PersistedSignedOpDocument {
                document: SignedOpDocument::create(descriptor, actor, limits)?,
                revision: None,
            });
        };
        if snapshot.descriptor != stored_descriptor {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }

        let mut document = SignedOpDocument::load(descriptor, actor, &snapshot.bytes, limits)?;
        if canonical_heads(document.heads()) != snapshot.heads {
            return Err(DocumentRegistryError::PersistedHeadsMismatch);
        }
        Ok(PersistedSignedOpDocument {
            document,
            revision: Some(snapshot.revision),
        })
    }

    pub fn load_for_peer(
        &self,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
    ) -> Result<(PersistedSignedOpDocument, Option<PeerSyncStateSnapshot>), DocumentRegistryError>
    {
        let stored_descriptor = to_store_descriptor(&descriptor)?;
        if let Some(cache) = self.cache.filter(|cache| cache.enabled()) {
            let (summary, peer_state) = self.repository.summary_with_peer_sync_state(
                descriptor.account_id,
                descriptor.document_id,
                peer_key,
            )?;
            if summary.is_none() && peer_state.is_some() {
                return Err(DocumentRegistryError::PeerStateWithoutDocument);
            }
            if let Some(summary) = summary {
                if summary.descriptor != stored_descriptor {
                    return Err(DocumentRegistryError::DescriptorMismatch);
                }
                if let Some(document) = cache.get(&summary, &actor, limits) {
                    return Ok((
                        PersistedSignedOpDocument {
                            document,
                            revision: Some(summary.revision),
                        },
                        peer_state,
                    ));
                }
            }
        }
        let loaded = self.repository.get_with_peer_sync_state(
            descriptor.account_id,
            descriptor.document_id,
            peer_key,
        )?;
        if loaded.document.is_none() && loaded.peer_state.is_some() {
            return Err(DocumentRegistryError::PeerStateWithoutDocument);
        }
        let persisted = match loaded.document {
            Some(snapshot) => {
                if snapshot.descriptor != stored_descriptor {
                    return Err(DocumentRegistryError::DescriptorMismatch);
                }
                let mut document =
                    SignedOpDocument::load(descriptor, actor.clone(), &snapshot.bytes, limits)?;
                if canonical_heads(document.heads()) != snapshot.heads {
                    return Err(DocumentRegistryError::PersistedHeadsMismatch);
                }
                if let Some(cache) = self.cache {
                    cache.cold_load(document.metrics().change_count, snapshot.bytes.len());
                    cache.remember(
                        hub_store::DocumentSummary {
                            descriptor: snapshot.descriptor.clone(),
                            revision: snapshot.revision,
                            heads: snapshot.heads.clone(),
                            byte_len: snapshot.bytes.len(),
                        },
                        actor.clone(),
                        limits,
                        &mut document,
                    );
                }
                PersistedSignedOpDocument {
                    document,
                    revision: Some(snapshot.revision),
                }
            }
            None => PersistedSignedOpDocument {
                document: SignedOpDocument::create(descriptor, actor, limits)?,
                revision: None,
            },
        };
        Ok((persisted, loaded.peer_state))
    }

    /// Persists local state and atomically clears reusable peer sync state.
    pub(super) fn persist_and_clear_peer_states(
        &self,
        persisted: &mut PersistedSignedOpDocument,
    ) -> Result<u64, DocumentRegistryError> {
        let descriptor = to_store_descriptor(persisted.document.descriptor())?;
        let heads = canonical_heads(persisted.document.heads());
        let bytes = persisted.document.save()?;
        let snapshot =
            self.repository
                .compare_and_replace(&descriptor, persisted.revision, &heads, &bytes)?;
        persisted.revision = Some(snapshot.revision);
        Ok(snapshot.revision)
    }

    pub(super) fn commit_peer_candidate(
        &self,
        persisted: &mut PersistedSignedOpDocument,
        mut candidate: SignedOpDocument,
        bytes: Vec<u8>,
        expected_authority: &hub_store::PeerCommitAuthority,
        peer_update: PeerSyncStateUpdate,
    ) -> Result<PeerSyncStateSnapshot, DocumentRegistryError> {
        if candidate.descriptor() != persisted.document.descriptor() {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let descriptor = to_store_descriptor(candidate.descriptor())?;
        let heads = canonical_heads(candidate.heads());
        let commit = self.repository.compare_and_replace_with_peer_state(
            &descriptor,
            persisted.revision,
            expected_authority,
            &heads,
            &bytes,
            &peer_update,
        )?;
        let peer_state = commit
            .peer_states
            .into_iter()
            .find(|state| state.key == peer_update.key)
            .ok_or(DocumentRegistryError::CommittedPeerStateMissing)?;
        persisted.document = candidate;
        persisted.set_revision(commit.document.revision);
        if let Some(cache) = self.cache {
            let actor = persisted.document.actor().clone();
            let limits = persisted.document.limits();
            cache.remember(
                hub_store::DocumentSummary {
                    descriptor: commit.document.descriptor.clone(),
                    revision: commit.document.revision,
                    heads: commit.document.heads.clone(),
                    byte_len: commit.document.bytes.len(),
                },
                actor,
                limits,
                &mut persisted.document,
            );
        }
        Ok(peer_state)
    }

    pub(super) fn commit_peer_state_only(
        &self,
        persisted: &mut PersistedSignedOpDocument,
        expected_authority: &hub_store::PeerCommitAuthority,
        peer_update: PeerSyncStateUpdate,
    ) -> Result<PeerSyncStateSnapshot, DocumentRegistryError> {
        let descriptor = to_store_descriptor(persisted.document.descriptor())?;
        let expected_revision = persisted
            .revision()
            .ok_or(DocumentRegistryError::PeerStateOnlyNeedsDocument)?;
        let commit = self.repository.commit_peer_state_only(
            &descriptor,
            expected_revision,
            expected_authority,
            &peer_update,
        )?;
        let peer_state = commit
            .peer_states
            .into_iter()
            .find(|state| state.key == peer_update.key)
            .ok_or(DocumentRegistryError::CommittedPeerStateMissing)?;
        persisted.set_revision(commit.document.revision);
        Ok(peer_state)
    }
}

pub struct PersistedSignedOpDocument {
    document: SignedOpDocument,
    revision: Option<u64>,
}

impl PersistedSignedOpDocument {
    #[must_use]
    pub const fn revision(&self) -> Option<u64> {
        self.revision
    }

    #[must_use]
    pub const fn document(&self) -> &SignedOpDocument {
        &self.document
    }

    pub const fn document_mut(&mut self) -> &mut SignedOpDocument {
        &mut self.document
    }

    pub(super) fn set_revision(&mut self, revision: u64) {
        self.revision = Some(revision);
    }
}

pub(super) fn to_store_descriptor(
    descriptor: &AccountDocumentDescriptor,
) -> Result<DocumentDescriptor, DocumentRegistryError> {
    descriptor.validate()?;
    let stored = DocumentDescriptor::new(descriptor.account_id, descriptor.body.clone())?;
    if stored.document_id != descriptor.document_id {
        return Err(DocumentRegistryError::DescriptorMismatch);
    }
    Ok(stored)
}

pub(super) fn canonical_heads(heads: Vec<ChangeHash>) -> Vec<DocumentHead> {
    let mut heads = heads.into_iter().map(|head| head.0).collect::<Vec<_>>();
    heads.sort_unstable();
    heads
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentRegistryError {
    #[error("application and stored document descriptors do not match")]
    DescriptorMismatch,
    #[error("persisted document heads do not match saved Automerge bytes")]
    PersistedHeadsMismatch,
    #[error("peer sync state exists without its document")]
    PeerStateWithoutDocument,
    #[error("peer-state-only commit requires a persisted document")]
    PeerStateOnlyNeedsDocument,
    #[error("atomic document commit omitted the updated peer sync state")]
    CommittedPeerStateMissing,
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Store(#[from] DocumentStoreError),
}
