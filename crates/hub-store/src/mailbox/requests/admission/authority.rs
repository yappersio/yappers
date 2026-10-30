//! Node admission shares the lane authorizer and complete union with existing
//! peer governance. Missing historical anchors remain pending, never guessed.
use super::*;
use hub_core::ids::ManifestId;
use hub_viewbase::{
    RelationshipLaneQuarantine, RelationshipRequestInput, RelationshipRequestStatus,
    reduce_relationship_request,
};

pub(super) fn validate_node(
    repo: &MailboxRepository<'_>,
    request: &RequestPlain,
    governance: &ValidatedGovernanceClosure,
) -> MailboxResult<()> {
    let anchor = ManifestId::from_bytes(
        request
            .ext
            .author_manifest_id
            .ok_or(MailboxError::InvalidInput("request has no author anchor"))?,
    );
    let mut manifests = governance.manifest_catalog().clone();
    if manifests.manifest(anchor).is_none() {
        let historical = repo
            .store
            .manifests()
            .get_trusted(request.sender, anchor)
            .map_err(|_| MailboxError::PendingAuthority)?
            .ok_or_else(|| {
                tracing::debug!("request author anchor is absent from retained governance");
                MailboxError::PendingAuthority
            })?;
        manifests
            .validate_and_insert_from_trusted_anchor(&historical, governance.manifest().manifest_id)
            .map_err(|_| MailboxError::PendingAuthority)?;
    }
    let reduction = reduce_relationship_request(RelationshipRequestInput {
        freeze_openings: std::sync::Arc::from([]),
        owner: request.recipient,
        peer: request.sender,
        request,
        governance: Some(governance.complete_governance()),
        manifests: &manifests,
        // Durable lane/direction denials are checked again by the document writer.
        quarantine: RelationshipLaneQuarantine::default(),
    });
    match reduction.status() {
        RelationshipRequestStatus::Accepted => Ok(()),
        RelationshipRequestStatus::Buffered(reason) => {
            tracing::debug!(?reason, "request author reduction remains buffered");
            Err(MailboxError::PendingAuthority)
        }
        RelationshipRequestStatus::Unknown(part) => Err(MailboxError::Unsupported(*part)),
        RelationshipRequestStatus::Rejected(_) => {
            Err(MailboxError::InvalidInput("request author is denied"))
        }
    }
}
