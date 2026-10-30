//! Node admission shares the lane authorizer and complete union with existing
//! peer governance. Missing historical anchors remain pending, never guessed.
use super::*;
use hub_viewbase::{
    RelationshipLaneQuarantine, RelationshipRequestInput, RelationshipRequestStatus,
    reduce_relationship_request,
};

pub(super) fn validate_node(
    repo: &MailboxRepository<'_>,
    request: &RequestPlain,
    governance: &ValidatedGovernanceClosure,
) -> MailboxResult<()> {
    let mut manifests = governance.manifest_catalog().clone();
    match repo.resolve_request_anchor(
        request,
        governance.operations(),
        governance.complete_governance(),
        &mut manifests,
    )? {
        crate::mailbox::requests::RequestAnchorResolution::Ready => {}
        crate::mailbox::requests::RequestAnchorResolution::Buffered
        | crate::mailbox::requests::RequestAnchorResolution::GovernanceUnavailable => {
            return Err(MailboxError::PendingAuthority);
        }
        crate::mailbox::requests::RequestAnchorResolution::Unauthorized => {
            return Err(MailboxError::InvalidInput(
                "request authorization keys differ",
            ));
        }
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
