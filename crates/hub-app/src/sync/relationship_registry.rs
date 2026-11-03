use hub_core::{device_sync::SyncBudget, device_sync::SyncOpen, document::SyncDocumentDescriptor};
use hub_crypto::DeviceKeyBundle;
use hub_store::{
    DocumentRepository, DocumentStoreError, PeerCommitAuthority, PeerSyncKey,
    PeerSyncStateSnapshot, PeerSyncStateUpdate, RelationshipDocumentDescriptor, Store,
    SyncedRelationshipCommit,
};
use hub_viewbase::{RelationshipDocument, RelationshipDocumentError};

use super::{AuthorizedPeerContext, NegotiatedSyncBudget};
use crate::{HubApp, SyncAuthorityStateError};

impl HubApp {
    pub fn build_relationship_sync_open(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        local_device: &DeviceKeyBundle,
        budget: SyncBudget,
    ) -> Result<SyncOpen, RelationshipDocumentRegistryError> {
        let account_id = descriptor.account_id();
        let snapshot = self.store().documents().get_relationship(descriptor)?;
        let advertised_heads = match snapshot {
            Some(snapshot) => snapshot.heads,
            None => {
                RelationshipDocument::new(descriptor.id_body.clone())?
                    .save()?
                    .heads
            }
        };
        let before = self
            .store()
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        let open = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state
                .owner
                .ensure_durable_frontier(&before)
                .map_err(SyncAuthorityStateError::from)?;
            state
                .owner
                .build_open_descriptor(
                    local_device.device_id(),
                    local_device.generation(),
                    account_id,
                    descriptor.document_id,
                    SyncDocumentDescriptor::relationship(descriptor.id_body.clone()),
                    advertised_heads,
                    budget,
                )
                .map_err(SyncAuthorityStateError::from)?
        };
        self.ensure_governance_stable(account_id, &before)?;
        Ok(open)
    }

    pub fn validate_relationship_sync_open(
        &self,
        context: &AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: &RelationshipDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<NegotiatedSyncBudget, SyncAuthorityStateError> {
        let account_id = descriptor.account_id();
        let before = self
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        let budget = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state.owner.ensure_durable_frontier(&before)?;
            state.owner.validate_open_descriptor(
                context,
                open,
                account_id,
                descriptor.document_id,
                &SyncDocumentDescriptor::relationship(descriptor.id_body.clone()),
                local_budget,
            )?
        };
        self.ensure_governance_stable(account_id, &before)?;
        Ok(budget)
    }
}

pub struct RelationshipDocumentRegistry<'store> {
    store: &'store Store,
    repository: DocumentRepository<'store>,
}

impl<'store> RelationshipDocumentRegistry<'store> {
    #[must_use]
    pub fn new(store: &'store Store) -> Self {
        Self {
            store,
            repository: store.documents(),
        }
    }

    pub fn load_for_peer(
        &self,
        descriptor: RelationshipDocumentDescriptor,
        peer_key: PeerSyncKey,
    ) -> Result<
        (PersistedRelationshipDocument, Option<PeerSyncStateSnapshot>),
        RelationshipDocumentRegistryError,
    > {
        let loaded = self
            .repository
            .get_relationship_with_peer_sync_state(&descriptor, peer_key)?;
        let (document, revision) = match loaded.document {
            Some(snapshot) => {
                if snapshot.descriptor != descriptor {
                    return Err(RelationshipDocumentRegistryError::DescriptorMismatch);
                }
                let mut document =
                    RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
                if document.save()?.heads != snapshot.heads {
                    return Err(RelationshipDocumentRegistryError::PersistedHeadsMismatch);
                }
                (document, Some(snapshot.revision))
            }
            None => {
                if loaded.peer_state.is_some() {
                    return Err(RelationshipDocumentRegistryError::OrphanPeerState);
                }
                (RelationshipDocument::new(descriptor.id_body.clone())?, None)
            }
        };
        Ok((
            PersistedRelationshipDocument {
                descriptor,
                document,
                revision,
            },
            loaded.peer_state,
        ))
    }

    pub fn commit_peer_candidate(
        &self,
        persisted: &mut PersistedRelationshipDocument,
        mut candidate: RelationshipDocument,
        expected_authority: &PeerCommitAuthority,
        peer_update: PeerSyncStateUpdate,
    ) -> Result<SyncedRelationshipCommit, RelationshipDocumentRegistryError> {
        if candidate.descriptor() != &persisted.descriptor.id_body {
            return Err(RelationshipDocumentRegistryError::DescriptorMismatch);
        }
        let records = candidate.records()?;
        let usage_guard = self
            .store
            .relationships()
            .prepare_sync_usage_guard(persisted.descriptor.account_id())?;
        let evidence = self
            .store
            .account_views()
            .load_relationship_sync_candidate(
                persisted.descriptor.account_id(),
                persisted.descriptor.id_body.peer_account,
            )?;
        let reductions = crate::account_view_publication::validate_synced_relationship_records(
            persisted.descriptor.account_id(),
            &persisted.descriptor.id_body,
            &records,
            &evidence,
        )?;
        let peer_frontier = evidence
            .peer_governance()
            .iter()
            .find(|peer| peer.peer_account == persisted.descriptor.id_body.peer_account)
            .and_then(|peer| peer.frontier.as_ref());
        let reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == persisted.descriptor.document_id);
        let growth_view = crate::account_view_publication::prepare_growth_account_view(
            self.store,
            persisted.descriptor.account_id(),
            Some(persisted.descriptor.id_body.peer_account),
        )?;
        let growth = self.store.relationships().prepare_growth_admission(
            &growth_view.evidence,
            &growth_view.checkpoint,
            persisted.descriptor.id_body.peer_account,
        )?;
        let commit = self
            .store
            .relationships()
            .commit_synced_document_with_growth_admission(
                &persisted.descriptor,
                persisted.revision,
                expected_authority,
                peer_frontier,
                evidence.quarantine_frontier(),
                reservation,
                &usage_guard,
                &mut candidate,
                &reductions,
                &peer_update,
                Some(&growth),
            )?;
        if commit.document_changed {
            persisted.document = candidate;
        }
        persisted.revision = Some(commit.document.revision);
        Ok(commit)
    }
}

pub struct PersistedRelationshipDocument {
    descriptor: RelationshipDocumentDescriptor,
    document: RelationshipDocument,
    revision: Option<u64>,
}

impl PersistedRelationshipDocument {
    #[must_use]
    pub const fn revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn document_mut(&mut self) -> &mut RelationshipDocument {
        &mut self.document
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipDocumentRegistryError {
    #[error("application and stored relationship descriptors do not match")]
    DescriptorMismatch,
    #[error("persisted relationship heads do not match saved Automerge bytes")]
    PersistedHeadsMismatch,
    #[error("peer sync state exists without its relationship document")]
    OrphanPeerState,
    #[error(transparent)]
    Document(#[from] RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] DocumentStoreError),
    #[error(transparent)]
    RelationshipStore(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    EvidenceStore(#[from] hub_store::AccountViewEvidenceStoreError),
    #[error(transparent)]
    Publication(Box<crate::account_view_publication::AccountViewPublicationError>),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

impl From<crate::account_view_publication::AccountViewPublicationError>
    for RelationshipDocumentRegistryError
{
    fn from(error: crate::account_view_publication::AccountViewPublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}

impl HubApp {
    /// Restore original records through the same authority, quota and CAS gate as sibling sync.
    pub(crate) fn adopt_relationship_records(
        &self,
        local: hub_core::ids::AccountId,
        peer: hub_core::ids::AccountId,
        records: &[hub_core::relationship_publication::RelationshipDocumentRecord],
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let body = hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        };
        let descriptor = RelationshipDocumentDescriptor::new(body.clone())?;
        let store = self.store();
        let snapshot = store.documents().get_relationship(&descriptor)?;
        let mut candidate = match &snapshot {
            Some(snapshot) => RelationshipDocument::load(body.clone(), &snapshot.bytes)?,
            None => RelationshipDocument::new(body.clone())?,
        };
        let before = candidate.records()?.len();
        candidate.apply_records(records)?;
        let records = candidate.records()?;
        if records.len() == before {
            return Ok(false);
        }
        let authority =
            PeerCommitAuthority::new(store.governance().persisted_frontier_token(local)?)?;
        let usage = store.relationships().prepare_sync_usage_guard(local)?;
        let evidence = store
            .account_views()
            .load_relationship_sync_candidate(local, peer)?;
        let reductions = crate::account_view_publication::validate_synced_relationship_records(
            local, &body, &records, &evidence,
        )?;
        let peer_frontier = evidence
            .peer_governance()
            .iter()
            .find(|state| state.peer_account == peer)
            .and_then(|state| state.frontier.as_ref());
        let reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == descriptor.document_id);
        let growth_view =
            crate::account_view_publication::prepare_growth_account_view(store, local, Some(peer))?;
        let growth = store.relationships().prepare_growth_admission(
            &growth_view.evidence,
            &growth_view.checkpoint,
            peer,
        )?;
        store.relationships().commit_adopted_history(
            &descriptor,
            snapshot.as_ref().map(|snapshot| snapshot.revision),
            &authority,
            peer_frontier,
            evidence.quarantine_frontier(),
            reservation,
            &usage,
            &mut candidate,
            &reductions,
            &growth,
        )?;
        self.account_view_after_write(local)?;
        self.notify_peer_account_state_changed(local, peer);
        Ok(true)
    }
}
