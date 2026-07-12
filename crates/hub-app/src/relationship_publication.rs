use hub_core::ids::{AccountId, PacketId};
use hub_store::{
    AccountViewCheckpointStoreError, PublishedRelationshipPublication, RelationshipStoreError,
    Store,
};
use hub_viewbase::{
    RelationshipDocumentBaseline, RelationshipDocumentError, RelationshipLaneReduction,
    prepare_relationship_document_publication,
};

use crate::account_view_publication::{
    AccountViewPublicationError, prepare_account_view_publication_v2,
};

pub(crate) fn publish_staged_relationship(
    store: &Store,
    local_account: AccountId,
    packet_id: PacketId,
    verified_lane: &RelationshipLaneReduction,
) -> Result<Option<PublishedRelationshipPublication>, RelationshipPublicationError> {
    let repository = store.relationships();
    let Some(candidate) = repository.load_staged_publication(local_account, packet_id)? else {
        let Some(recovery) = repository.load_published_publication(local_account, packet_id)?
        else {
            return Ok(None);
        };
        finalize_account_view(store, local_account, packet_id)?;
        return Ok(Some(PublishedRelationshipPublication {
            marker: recovery.marker,
            document: recovery.document,
        }));
    };
    let publication = prepare_relationship_document_publication(
        candidate.staging.relationship_descriptor.clone(),
        candidate
            .document
            .as_ref()
            .map(|document| RelationshipDocumentBaseline {
                revision: document.revision,
                heads: &document.heads,
                bytes: &document.bytes,
            }),
        candidate.staging.records.as_slice(),
    )?;
    let published = repository
        .publish_staged_relationship(&candidate, verified_lane, &publication)
        .map_err(RelationshipPublicationError::from)?;
    finalize_account_view(store, local_account, packet_id)?;
    Ok(Some(published))
}

fn finalize_account_view(
    store: &Store,
    local_account: AccountId,
    packet_id: PacketId,
) -> Result<(), RelationshipPublicationError> {
    let recovery = store
        .relationships()
        .load_published_publication(local_account, packet_id)?
        .ok_or(RelationshipPublicationError::PublicationChanged)?;
    let result = prepare_account_view_publication_v2(store, local_account, packet_id)
        .map_err(RelationshipPublicationError::from)
        .and_then(|prepared| {
            store
                .account_views_v2()
                .publish_validated_checkpoint(&prepared.evidence, &prepared.checkpoint)
                .map_err(RelationshipPublicationError::from)
        });
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.is_retryable() => Err(error),
        Err(_) => {
            store.relationships().terminate_published_with_hold(
                &recovery.marker,
                hub_core::relationship_store::RelationshipPeerHoldReasonV1::AUTHORITY_CHANGED,
            )?;
            Err(RelationshipPublicationError::TerminalHoldInstalled)
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RelationshipPublicationError {
    #[error(transparent)]
    Document(#[from] RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] RelationshipStoreError),
    #[error("account-view publication failed: {0}")]
    AccountView(Box<AccountViewPublicationError>),
    #[error(transparent)]
    Checkpoint(#[from] AccountViewCheckpointStoreError),
    #[error("relationship publication changed during recovery")]
    PublicationChanged,
    #[error("relationship authority became unavailable; permanent peer hold installed")]
    TerminalHoldInstalled,
}

impl From<AccountViewPublicationError> for RelationshipPublicationError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::AccountView(Box::new(error))
    }
}

impl RelationshipPublicationError {
    fn is_retryable(&self) -> bool {
        match self {
            Self::AccountView(error) => error.is_retryable(),
            Self::Checkpoint(
                AccountViewCheckpointStoreError::CandidateChanged
                | AccountViewCheckpointStoreError::Store(_)
                | AccountViewCheckpointStoreError::Governance(
                    hub_store::GovernanceStoreError::Store(_),
                )
                | AccountViewCheckpointStoreError::Source(hub_store::SourceStoreError::Store(_))
                | AccountViewCheckpointStoreError::Manifest(hub_store::ManifestStoreError::Store(_))
                | AccountViewCheckpointStoreError::Document(hub_store::DocumentStoreError::Store(_))
                | AccountViewCheckpointStoreError::Relationship(
                    hub_store::RelationshipStoreError::Store(_),
                ),
            ) => true,
            Self::Store(hub_store::RelationshipStoreError::Store(_)) => true,
            Self::PublicationChanged => true,
            _ => false,
        }
    }
}
