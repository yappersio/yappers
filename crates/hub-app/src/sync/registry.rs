use automerge::ChangeHash;
use hub_store::{
    DocumentDescriptor, DocumentHead, DocumentRepository, DocumentStoreError, DocumentSummary,
    PeerSyncKey, PeerSyncStateSnapshot, PeerSyncStateUpdate, Store,
};

use super::{
    AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, SignedOpDocument,
    cache::CachedUpdate, document::DocumentPersist,
};

pub struct DocumentRegistry<'store> {
    repository: DocumentRepository<'store>,
    cache: Option<&'store super::VerifiedDocumentCache>,
}

/// A verified document loaded outside the owner lock at an exact summary.
pub(super) struct PreloadedDocument {
    document: SignedOpDocument,
    summary: DocumentSummary,
}

/// A peer's verified document with the exact stored summary it was loaded at.
pub(super) struct PeerDocument<'document> {
    pub(super) document: &'document mut SignedOpDocument,
    /// `None` before the document's first commit.
    pub(super) summary: Option<&'document DocumentSummary>,
    pub(super) peer_state: Option<PeerSyncStateSnapshot>,
}

impl<'store> DocumentRegistry<'store> {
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
            DocumentSummary,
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
            document.receive_sync_message(state, message.clone(), Some(summary.byte_len), true)
        }) else {
            return Ok(None);
        };
        let received = result.map_err(|error| DocumentRegistryError::Document(*error.error))?;
        Ok(Some((summary, peer_state, received.metrics)))
    }
    pub(super) fn commit_cached_peer_state(
        &self,
        summary: &DocumentSummary,
        authority: &hub_store::PeerCommitAuthority,
        update: &PeerSyncStateUpdate,
    ) -> Result<PeerSyncStateSnapshot, DocumentRegistryError> {
        Ok(self
            .repository
            .commit_peer_state_only_summary(summary, authority, update)?)
    }

    /// Cold-loads and verifies the stored document outside the owner lock when
    /// the cache cannot serve its current summary, so sessions of one document
    /// never serialize history loads. Nothing is preloaded for a cache hit or a
    /// document that does not exist yet.
    pub(super) fn preload(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
    ) -> Result<Option<PreloadedDocument>, DocumentRegistryError> {
        let stored_descriptor = to_store_descriptor(descriptor)?;
        if let Some(cache) = self.cache.filter(|cache| cache.enabled())
            && let (Some(summary), _) = self.repository.summary_with_peer_sync_state(
                descriptor.account_id,
                descriptor.document_id,
                peer_key,
            )?
            && cache.contains(&summary, actor, limits)
        {
            return Ok(None);
        }
        let Some(snapshot) = self
            .repository
            .get(descriptor.account_id, descriptor.document_id)?
        else {
            return Ok(None);
        };
        self.load_snapshot(descriptor, &stored_descriptor, actor, limits, snapshot)
            .map(|(document, summary)| Some(PreloadedDocument { document, summary }))
    }

    /// Runs `run` on this peer's verified document: the cached object for the
    /// exact stored summary, else a document preloaded at that same summary,
    /// else one cold load. A loaded document is admitted to the cache
    /// afterwards unless `run` discards it. Nothing is forked or copied; `run`
    /// mutates in place and reports how it left the document.
    pub(super) fn with_peer_document<T>(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        peer_key: PeerSyncKey,
        preloaded: Option<PreloadedDocument>,
        run: impl FnOnce(PeerDocument<'_>) -> (T, CachedUpdate),
    ) -> Result<T, DocumentRegistryError> {
        let stored_descriptor = to_store_descriptor(descriptor)?;
        let (summary, peer_state) = self.repository.summary_with_peer_sync_state(
            descriptor.account_id,
            descriptor.document_id,
            peer_key,
        )?;
        if summary.is_none() && peer_state.is_some() {
            return Err(DocumentRegistryError::PeerStateWithoutDocument);
        }
        if summary
            .as_ref()
            .is_some_and(|summary| summary.descriptor != stored_descriptor)
        {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let mut run = Some(run);
        let mut peer_state = Some(peer_state);
        if let (Some(cache), Some(summary)) =
            (self.cache.filter(|cache| cache.enabled()), summary.as_ref())
            && let Some(value) = cache.update(summary, actor, limits, |document| {
                let run = run.take().expect("cache runs a hit once");
                run(PeerDocument {
                    document,
                    summary: Some(summary),
                    peer_state: peer_state.take().flatten(),
                })
            })
        {
            return Ok(value);
        }
        let run = run.take().expect("a cache miss leaves the run unused");
        let preloaded = preloaded.filter(|preloaded| summary.as_ref() == Some(&preloaded.summary));
        let (mut document, summary, peer_state) = match preloaded {
            Some(preloaded) => (
                preloaded.document,
                Some(preloaded.summary),
                peer_state.take().flatten(),
            ),
            None => {
                let loaded = self.repository.get_with_peer_sync_state(
                    descriptor.account_id,
                    descriptor.document_id,
                    peer_key,
                )?;
                if loaded.document.is_none() && loaded.peer_state.is_some() {
                    return Err(DocumentRegistryError::PeerStateWithoutDocument);
                }
                match loaded.document {
                    Some(snapshot) => {
                        let (document, summary) = self.load_snapshot(
                            descriptor,
                            &stored_descriptor,
                            actor,
                            limits,
                            snapshot,
                        )?;
                        (document, Some(summary), loaded.peer_state)
                    }
                    None => (
                        SignedOpDocument::create(descriptor.clone(), actor.clone(), limits)?,
                        None,
                        loaded.peer_state,
                    ),
                }
            }
        };
        let (value, update) = run(PeerDocument {
            document: &mut document,
            summary: summary.as_ref(),
            peer_state,
        });
        let admitted = match update {
            CachedUpdate::Unchanged => summary,
            CachedUpdate::Committed(summary) => Some(summary),
            CachedUpdate::Discard => None,
        };
        if let (Some(cache), Some(summary)) = (self.cache, admitted) {
            cache.remember(summary, actor.clone(), limits, document);
        }
        Ok(value)
    }

    /// Runs `run` on this device's verified document for a local write, under the caller's
    /// owner lock: the cached object for the exact stored summary, else one cold load, else a
    /// new document (`None` summary). Like [`Self::with_peer_document`], `run` reports how it
    /// left the document and a committed one is kept in the cache at its new summary.
    pub(super) fn with_local_document<T>(
        &self,
        descriptor: &AccountDocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        run: impl FnOnce(&mut SignedOpDocument, Option<&DocumentSummary>) -> (T, CachedUpdate),
    ) -> Result<T, DocumentRegistryError> {
        let stored_descriptor = to_store_descriptor(descriptor)?;
        let summary = self
            .repository
            .summary(descriptor.account_id, descriptor.document_id)?;
        if summary
            .as_ref()
            .is_some_and(|summary| summary.descriptor != stored_descriptor)
        {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let mut run = Some(run);
        if let (Some(cache), Some(summary)) =
            (self.cache.filter(|cache| cache.enabled()), summary.as_ref())
            && let Some(value) = cache.update(summary, actor, limits, |document| {
                let run = run.take().expect("cache runs a hit once");
                run(document, Some(summary))
            })
        {
            return Ok(value);
        }
        let run = run.take().expect("a cache miss leaves the run unused");
        let (mut document, summary) = match self
            .repository
            .get(descriptor.account_id, descriptor.document_id)?
        {
            Some(snapshot) => {
                let (document, summary) =
                    self.load_snapshot(descriptor, &stored_descriptor, actor, limits, snapshot)?;
                (document, Some(summary))
            }
            None => (
                SignedOpDocument::create(descriptor.clone(), actor.clone(), limits)?,
                None,
            ),
        };
        let (value, update) = run(&mut document, summary.as_ref());
        let admitted = match update {
            CachedUpdate::Unchanged => summary,
            CachedUpdate::Committed(summary) => Some(summary),
            CachedUpdate::Discard => None,
        };
        if let (Some(cache), Some(summary)) = (self.cache, admitted) {
            cache.remember(summary, actor.clone(), limits, document);
        }
        Ok(value)
    }

    fn load_snapshot(
        &self,
        descriptor: &AccountDocumentDescriptor,
        stored_descriptor: &DocumentDescriptor,
        actor: &DocumentActor,
        limits: DocumentLimits,
        snapshot: hub_store::DocumentSnapshot,
    ) -> Result<(SignedOpDocument, DocumentSummary), DocumentRegistryError> {
        if snapshot.descriptor != *stored_descriptor {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let mut document =
            SignedOpDocument::load(descriptor.clone(), actor.clone(), &snapshot.bytes, limits)?;
        if canonical_heads(document.heads()) != snapshot.heads {
            return Err(DocumentRegistryError::PersistedHeadsMismatch);
        }
        if let Some(cache) = self.cache {
            cache.cold_load(document.metrics().change_count, snapshot.bytes.len());
        }
        let summary = DocumentSummary {
            descriptor: snapshot.descriptor,
            revision: snapshot.revision,
            heads: snapshot.heads,
            byte_len: snapshot.bytes.len(),
        };
        Ok((document, summary))
    }

    /// Commits a validated received document change and one peer state in one
    /// store transaction: appended delta bytes or a full replacement.
    pub(super) fn commit_peer_receive(
        &self,
        document: &mut SignedOpDocument,
        summary: Option<&DocumentSummary>,
        persist: DocumentPersist,
        expected_authority: &hub_store::PeerCommitAuthority,
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<(DocumentSummary, PeerSyncStateSnapshot), DocumentRegistryError> {
        let descriptor = to_store_descriptor(document.descriptor())?;
        let heads = canonical_heads(document.heads());
        match persist {
            DocumentPersist::Append(appended) => {
                let summary = summary.ok_or(DocumentRegistryError::CommitNeedsPersistedDocument)?;
                if summary.descriptor != descriptor {
                    return Err(DocumentRegistryError::DescriptorMismatch);
                }
                let commit = self.repository.compare_and_append_with_peer_state(
                    summary,
                    expected_authority,
                    &heads,
                    &appended,
                    peer_update,
                )?;
                Ok((commit.document, commit.peer_state))
            }
            DocumentPersist::Replace(bytes) => {
                let commit = self.repository.compare_and_replace_with_peer_state(
                    &descriptor,
                    summary.map(|summary| summary.revision),
                    expected_authority,
                    &heads,
                    &bytes,
                    peer_update,
                )?;
                let peer_state = commit
                    .peer_states
                    .into_iter()
                    .find(|state| state.key == peer_update.key)
                    .ok_or(DocumentRegistryError::CommittedPeerStateMissing)?;
                let summary = DocumentSummary {
                    descriptor: commit.document.descriptor,
                    revision: commit.document.revision,
                    heads: commit.document.heads,
                    byte_len: commit.document.bytes.len(),
                };
                Ok((summary, peer_state))
            }
        }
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

    /// Persists a local append to the stored document at `summary`. Every peer's sync state
    /// stays: the append only adds changes, so the heads each sibling shared are still held.
    pub(super) fn persist_local_append(
        &self,
        document: &mut SignedOpDocument,
        summary: &DocumentSummary,
    ) -> Result<DocumentSummary, DocumentRegistryError> {
        let descriptor = to_store_descriptor(document.descriptor())?;
        if descriptor != summary.descriptor {
            return Err(DocumentRegistryError::DescriptorMismatch);
        }
        let heads = canonical_heads(document.heads());
        let bytes = document.save()?;
        let snapshot =
            self.repository
                .compare_and_extend(&descriptor, summary.revision, &heads, &bytes)?;
        Ok(DocumentSummary {
            descriptor: snapshot.descriptor,
            revision: snapshot.revision,
            heads: snapshot.heads,
            byte_len: snapshot.bytes.len(),
        })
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
    #[error("peer-state-only or appended commit requires a persisted document")]
    CommitNeedsPersistedDocument,
    #[error("atomic document commit omitted the updated peer sync state")]
    CommittedPeerStateMissing,
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Store(#[from] DocumentStoreError),
}
