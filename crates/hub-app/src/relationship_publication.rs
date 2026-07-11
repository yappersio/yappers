use hub_core::ids::{AccountId, PacketId};
use hub_store::{PublishedRelationshipPublication, RelationshipStoreError, Store};
use hub_viewbase::{
    RelationshipDocumentBaseline, RelationshipDocumentError, RelationshipLaneReduction,
    prepare_relationship_document_publication,
};

pub(crate) fn publish_staged_relationship(
    store: &Store,
    local_account: AccountId,
    packet_id: PacketId,
    verified_lane: &RelationshipLaneReduction,
) -> Result<Option<PublishedRelationshipPublication>, RelationshipPublicationError> {
    let repository = store.relationships();
    let Some(candidate) = repository.load_staged_publication(local_account, packet_id)? else {
        return Ok(None);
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
    repository
        .publish_staged_relationship(&candidate, verified_lane, &publication)
        .map(Some)
        .map_err(Into::into)
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RelationshipPublicationError {
    #[error(transparent)]
    Document(#[from] RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] RelationshipStoreError),
}
