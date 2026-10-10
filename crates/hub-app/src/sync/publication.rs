use hub_core::{governance::SignedOp, ids::GovernanceOpId};
use hub_crypto::LocallyAuthoredSourceOperation;
use hub_store::{SourceAppendOutcome, SourceHead, SourceSelector, SourceStoreError, Store};

use crate::HubApp;

use super::{
    AccountDocumentDescriptor, AppendOutcome, DocumentActor, DocumentError, DocumentLimits,
    DocumentRegistry, DocumentRegistryError,
    registry::{canonical_heads, to_store_descriptor},
};

pub const MAX_RECOVERY_BATCH_RECORDS: usize = 64;

pub(crate) struct LocalDocumentPublisher<'store> {
    store: &'store Store,
}

impl<'store> LocalDocumentPublisher<'store> {
    #[must_use]
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_retirement(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        expected_governance_frontier: &[GovernanceOpId],
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        retirement: &hub_store::PreparedRelationshipRetirement,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let registry = DocumentRegistry::new(self.store);
        let mut persisted = registry.load_or_create(descriptor, actor, limits)?;
        persisted
            .document()
            .validate_operation(local_operation.operation())?;
        let document_append = persisted
            .document_mut()
            .append(local_operation.operation())?;
        let descriptor = to_store_descriptor(persisted.document().descriptor())?;
        let heads = canonical_heads(persisted.document_mut().heads());
        let bytes = persisted.document_mut().save()?;
        let commit = self.store.local_sources().append_with_retirement_document(
            local_operation,
            expected_source_head,
            expected_governance_frontier,
            &descriptor,
            persisted.revision(),
            &heads,
            &bytes,
            retirement,
        )?;
        Ok(LocalPublishOutcome {
            source_head: commit.source.head(),
            source_append: commit.source,
            document_revision: commit.document.revision,
            document_append,
        })
    }

    pub(crate) fn publish(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        expected_governance_frontier: Option<&[GovernanceOpId]>,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let registry = DocumentRegistry::new(self.store);
        let mut persisted = registry.load_or_create(descriptor, actor, limits)?;
        persisted
            .document()
            .validate_operation(local_operation.operation())?;
        let document_append = persisted
            .document_mut()
            .append(local_operation.operation())?;

        if persisted.revision().is_none() {
            let descriptor = to_store_descriptor(persisted.document().descriptor())?;
            let heads = canonical_heads(persisted.document_mut().heads());
            let bytes = persisted.document_mut().save()?;
            let commit = match expected_governance_frontier {
                Some(frontier) => self
                    .store
                    .local_sources()
                    .append_with_new_document_at_governance_frontier(
                        local_operation,
                        expected_source_head,
                        frontier,
                        &descriptor,
                        &heads,
                        &bytes,
                    )?,
                None => self.store.local_sources().append_with_new_document(
                    local_operation,
                    expected_source_head,
                    &descriptor,
                    &heads,
                    &bytes,
                )?,
            };
            persisted.set_revision(commit.document.revision);
            return Ok(LocalPublishOutcome {
                source_head: commit.source.head(),
                source_append: commit.source,
                document_revision: commit.document.revision,
                document_append,
            });
        }

        let source = match expected_governance_frontier {
            Some(frontier) => self
                .store
                .local_sources()
                .append_idempotent_at_governance_frontier(
                    local_operation,
                    expected_source_head,
                    frontier,
                )?,
            None => self
                .store
                .local_sources()
                .append_idempotent(local_operation, expected_source_head)?,
        };
        let document_revision = match document_append {
            AppendOutcome::Inserted => registry.persist_and_clear_peer_states(&mut persisted)?,
            AppendOutcome::AlreadyPresent => persisted
                .revision()
                .ok_or(PublicationError::MissingPersistedDocument)?,
        };
        Ok(LocalPublishOutcome {
            source_head: source.head(),
            source_append: source,
            document_revision,
            document_append,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn recover_document_batch(
        &self,
        selector: SourceSelector,
        from_source_seq: u64,
        max_records: usize,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<RecoveryReport, PublicationError> {
        if selector.account_id != descriptor.account_id {
            return Err(PublicationError::SelectorAccountMismatch);
        }
        if from_source_seq == 0 || max_records == 0 || max_records > MAX_RECOVERY_BATCH_RECORDS {
            return Err(PublicationError::InvalidRecoveryBatch);
        }
        let registry = DocumentRegistry::new(self.store);
        let mut persisted = registry.load_or_create(descriptor, actor, limits)?;
        let document_id = persisted.document().descriptor().document_id;
        let page = self
            .store
            .local_sources()
            .load_page(selector, from_source_seq, max_records)?;
        let scanned_operations = page.operations.len() as u64;
        let mut matching_operations = 0_u64;
        let mut inserted_operations = 0_u64;
        let mut already_present_operations = 0_u64;
        for operation in page.operations {
            if operation.unsigned.id_body.document_id != document_id {
                continue;
            }
            matching_operations += 1;
            match persisted.document_mut().append(&operation)? {
                AppendOutcome::Inserted => inserted_operations += 1,
                AppendOutcome::AlreadyPresent => already_present_operations += 1,
            }
        }
        // The last page ends at the head; pruned activity rows count as read (P-ACCOUNT-LOG AL5).
        let next_source_seq = page.next_source_seq.unwrap_or_else(|| {
            page.chain_head
                .map_or(from_source_seq, |head| head.source_seq.saturating_add(1))
                .max(from_source_seq)
        });
        let mut document_revision = persisted.revision();
        if inserted_operations > 0 {
            document_revision = Some(registry.persist_and_clear_peer_states(&mut persisted)?);
        }
        Ok(RecoveryReport {
            from_source_seq,
            next_source_seq,
            observed_source_head: page.chain_head,
            scanned_operations,
            matching_operations,
            inserted_operations,
            already_present_operations,
            document_revision,
        })
    }
}

pub struct LocalDocumentUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> LocalDocumentUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_retirement(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        expected_governance_frontier: &[GovernanceOpId],
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        retirement: &hub_store::PreparedRelationshipRetirement,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        LocalDocumentPublisher::new(self.app.store()).publish_retirement(
            local_operation,
            expected_source_head,
            expected_governance_frontier,
            descriptor,
            actor,
            limits,
            retirement,
        )
    }

    pub fn publish(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        LocalDocumentPublisher::new(self.app.store()).publish(
            local_operation,
            expected_source_head,
            None,
            descriptor,
            actor,
            limits,
        )
    }

    pub fn publish_at_governance_frontier(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        expected_governance_frontier: &[GovernanceOpId],
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        LocalDocumentPublisher::new(self.app.store()).publish(
            local_operation,
            expected_source_head,
            Some(expected_governance_frontier),
            descriptor,
            actor,
            limits,
        )
    }

    /// P-ACCOUNT-LOG AL6: commits a new account-core generation, built in memory with its
    /// rotating checkpoint and the original operations it carries, in the same write as the
    /// checkpoint's source append. Nothing is written when either is refused, for instance when
    /// a sibling's container of the same generation arrived first.
    pub(crate) fn publish_rotation(
        &self,
        local_operation: &LocallyAuthoredSourceOperation,
        expected_source_head: Option<SourceHead>,
        expected_governance_frontier: &[GovernanceOpId],
        document: &mut super::SignedOpDocument,
    ) -> Result<LocalPublishOutcome, PublicationError> {
        let descriptor = document.descriptor().clone();
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let stored = to_store_descriptor(&descriptor)?;
        let heads = canonical_heads(document.heads());
        let bytes = document.save()?;
        let commit = self
            .app
            .store()
            .local_sources()
            .append_with_new_document_at_governance_frontier(
                local_operation,
                expected_source_head,
                expected_governance_frontier,
                &stored,
                &heads,
                &bytes,
            )?;
        Ok(LocalPublishOutcome {
            source_head: commit.source.head(),
            source_append: commit.source,
            document_revision: commit.document.revision,
            document_append: AppendOutcome::Inserted,
        })
    }

    /// Persists a locally validated candidate without granting source-journal proof.
    pub fn persist_candidate(
        &self,
        persisted: &mut super::PersistedSignedOpDocument,
    ) -> Result<u64, PublicationError> {
        let descriptor = persisted.document().descriptor();
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        DocumentRegistry::new(self.app.store())
            .persist_and_clear_peer_states(persisted)
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn recover_document_batch(
        &self,
        selector: SourceSelector,
        from_source_seq: u64,
        max_records: usize,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<RecoveryReport, PublicationError> {
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        LocalDocumentPublisher::new(self.app.store()).recover_document_batch(
            selector,
            from_source_seq,
            max_records,
            descriptor,
            actor,
            limits,
        )
    }

    /// P-ACCOUNT-BACKUP adoption: merges verified original signed operations into the account
    /// document they were authored in, as sibling sync would, under the document's owner.
    /// Merging authorizes nothing; the account reduction still checks every record.
    pub(crate) fn merge_carried_operations(
        &self,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        operations: &[SignedOp],
    ) -> Result<CarriedOperationsMerge, PublicationError> {
        let owner = self
            .app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
        let registry = DocumentRegistry::new(self.app.store());
        let mut persisted = registry.load_or_create(descriptor, actor, limits)?;
        let mut merge = CarriedOperationsMerge::default();
        for operation in operations {
            // A refused record leaves the document as it was; the others still merge.
            match persisted.document_mut().append(operation) {
                Ok(AppendOutcome::Inserted) => merge.inserted += 1,
                Ok(AppendOutcome::AlreadyPresent) => {}
                Err(_) => merge.refused += 1,
            }
        }
        if merge.inserted > 0 {
            registry.persist_and_clear_peer_states(&mut persisted)?;
        }
        Ok(merge)
    }
}

/// What one [`LocalDocumentUseCases::merge_carried_operations`] call did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CarriedOperationsMerge {
    pub(crate) inserted: usize,
    pub(crate) refused: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalPublishOutcome {
    pub source_head: SourceHead,
    pub source_append: SourceAppendOutcome,
    pub document_revision: u64,
    pub document_append: AppendOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryReport {
    pub from_source_seq: u64,
    pub next_source_seq: u64,
    pub observed_source_head: Option<SourceHead>,
    pub scanned_operations: u64,
    pub matching_operations: u64,
    pub inserted_operations: u64,
    pub already_present_operations: u64,
    pub document_revision: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum PublicationError {
    #[error("document owner is unavailable")]
    DocumentOwnerUnavailable,
    #[error("source selector account does not match document account")]
    SelectorAccountMismatch,
    #[error("source journal recovery batch is outside its bounded limits")]
    InvalidRecoveryBatch,
    #[error("an already-published operation has no persisted document revision")]
    MissingPersistedDocument,
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Registry(#[from] DocumentRegistryError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
}
