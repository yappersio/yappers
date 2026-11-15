//! Public friend action outcomes and typed failures; no secret-bearing Debug.
use super::*;
/// Signed acceptance, exact delivery obligation and current resulting projection.
#[derive(Debug)]
pub struct AcceptedFriendRequest {
    /// Current live decision carrier; mailbox delivery uses the same enclosed packet.
    pub decision: FriendDecisionBody,
    /// Bounded paged authority plan for the existing live decision transport.
    pub authority_plan: hub_core::sender_authority::ArtifactAuthorityPagePlan,
    /// Signed lane event that records this public decision.
    pub event: SignedRelationshipEvent,
    /// Committed ordinary outbox and mailbox obligation for the exact decision.
    pub delivery: OutboxDelivery,
    /// Current published projection after the authoring transaction.
    pub checkpoint: hub_core::account_view::AccountViewCheckpoint,
}

/// One friendship [`FriendRequestAuthoring::end_friendship`] ended: the
/// removal, and the decision that carries it to the peer.
#[derive(Debug)]
pub struct EndedFriendship {
    /// Current live decision carrier; mailbox delivery uses the same enclosed packet.
    pub decision: FriendDecisionBody,
    /// Bounded paged authority plan for the existing live decision transport.
    pub authority_plan: hub_core::sender_authority::ArtifactAuthorityPagePlan,
    /// Signed lane event that records this public decision.
    pub event: SignedRelationshipEvent,
    /// Committed ordinary outbox and mailbox obligation for the exact decision.
    pub delivery: OutboxDelivery,
}

/// Signed R and its exact committed mailbox intent, with no packet identity.
pub struct AuthoredFriendRequest {
    /// Exact current live carrier around signed R.
    pub request: FriendRequestBody,
    /// Logical request identity selected once by its creating device.
    pub request_id: FriendRequestId,
    /// Requested document node, outside lane sequencing.
    pub node: RelationshipEventId,
    /// Exact frozen request/copies/seed/deadline for delivery retries.
    pub intent: hub_core::mailbox::storage_types::client_request::ClientRequestIntent,
    /// Current published projection after the authoring transaction.
    pub checkpoint: hub_core::account_view::AccountViewCheckpoint,
}

/// Typed friend-action failure; committed identities remain available to callers.
#[derive(Debug, thiserror::Error)]
pub enum AcceptFriendRequestError {
    /// Registered static decision MIME value could not be constructed.
    #[error("invalid registered friend decision content type")]
    InvalidDecisionContentType,
    /// Current mailbox control/capability state refused the friend operation.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    /// The pending node belongs to another creating device; it creates no resend intent here.
    #[error("this friend request is already pending")]
    RequestOwnedBySibling,
    /// Exact R committed, but neither its pending request nor the existing friendship projects.
    #[error("the committed friend request view is unavailable")]
    AuthoredRequestViewMissing {
        /// Exact committed requested-node identity.
        node: RelationshipEventId,
    },
    /// Current R/capability composition refused a missing or changed authority source.
    #[error(transparent)]
    MailboxRequest(Box<crate::mailbox::requests::RequestAuthorError>),

    /// Friend Limit Reached prevents completion of this friend action.
    #[error("Friend limit reached ({limit}); remove a friend to add another")]
    FriendLimitReached {
        /// Current accepted-friend limit.
        limit: usize,
    },
    /// Friend Ingress prevents completion of this friend action.
    #[error(transparent)]
    FriendIngress(Box<crate::FriendIngressError>),
    /// Crypto prevents completion of this friend action.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Canonical prevents completion of this friend action.
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    /// Limit prevents completion of this friend action.
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    /// Relationship prevents completion of this friend action.
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    /// Document Store prevents completion of this friend action.
    #[error(transparent)]
    DocumentStore(#[from] hub_store::DocumentStoreError),
    /// Relationship Document prevents completion of this friend action.
    #[error(transparent)]
    RelationshipDocument(#[from] hub_viewbase::RelationshipDocumentError),
    /// Lane prevents completion of this friend action.
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    /// Hub Card prevents completion of this friend action.
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    /// Manifest Authority prevents completion of this friend action.
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    /// Packet Retry Authority prevents completion of this friend action.
    #[error(transparent)]
    PacketRetryAuthority(#[from] crate::PacketRetryAuthorityError),
    /// Outbox prevents completion of this friend action.
    #[error(transparent)]
    Outbox(Box<OutboxStoreError>),
    /// Account View prevents completion of this friend action.
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    /// Rebuild prevents completion of this friend action.
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    /// Import Hub Card prevents completion of this friend action.
    #[error(transparent)]
    ImportHubCard(#[from] crate::ImportHubCardError),
    /// Entropy prevents completion of this friend action.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    /// Local Device Inactive, prevents completion of this friend action.
    #[error("local device is not active in the proved manifest")]
    LocalDeviceInactive,
    /// Local Device Key Mismatch, prevents completion of this friend action.
    #[error("local device keys do not match the proved manifest")]
    LocalDeviceKeyMismatch,
    /// Local Hub Card Mismatch, prevents completion of this friend action.
    #[error("local HubCard does not belong to the accepting account")]
    LocalHubCardMismatch,
    /// Self Request, prevents completion of this friend action.
    #[error("an account cannot send itself a friend request")]
    SelfRequest,
    /// Request Coordination Unavailable, prevents completion of this friend action.
    #[error("friend request authoring coordination is unavailable")]
    RequestCoordinationUnavailable,
    /// Outbox Payload prevents completion of this friend action.
    #[error(transparent)]
    OutboxPayload(#[from] hub_crypto::OutboxPayloadError),
    /// Pending Request Unavailable, prevents completion of this friend action.
    #[error("current pending request evidence is unavailable")]
    PendingRequestUnavailable,
    /// Account View Unavailable, prevents completion of this friend action.
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    /// Peer Route Unavailable, prevents completion of this friend action.
    #[error("current peer route is unavailable")]
    PeerRouteUnavailable,
    /// Event Rejected, prevents completion of this friend action.
    #[error("authored Accept event was rejected by viewbase")]
    EventRejected,
    /// Lane Sequence Exhausted, prevents completion of this friend action.
    #[error("local relationship lane sequence is exhausted")]
    LaneSequenceExhausted,
    /// Authored View Missing prevents completion of this friend action.
    #[error(
        "relationship event committed for delivery {delivery_id:?}, but rebuilt view is unavailable"
    )]
    AuthoredViewMissing {
        /// Exact committed ordinary delivery identity.
        delivery_id: hub_core::ids::DeliveryId,
    },
}

impl From<crate::mailbox::requests::RequestAuthorError> for AcceptFriendRequestError {
    fn from(error: crate::mailbox::requests::RequestAuthorError) -> Self {
        Self::MailboxRequest(Box::new(error))
    }
}

impl AcceptFriendRequestError {
    /// Whether an acceptance may read the view again after this refusal. Each such refusal
    /// wrote nothing: another local write already changed the view it prepared from, or the
    /// action reservation kept losing that race.
    pub(super) fn acceptance_preparation_changed(&self) -> bool {
        self.preparation_changed()
            || matches!(
                self,
                Self::Rebuild(error)
                    if crate::account_view_publication::lost_view_publication(error)
            )
            || matches!(self, Self::RequestCoordinationUnavailable)
    }

    pub(super) fn preparation_changed(&self) -> bool {
        use hub_store::{RelationshipStoreError, mailbox::MailboxError};
        let mailbox_changed = |error: &MailboxError| {
            matches!(error, MailboxError::StateChanged)
                || matches!(error, MailboxError::Relationship(error)
                if matches!(error.as_ref(), RelationshipStoreError::RetirementCasConflict | RelationshipStoreError::PublicationCasConflict))
        };
        match self {
            Self::Relationship(
                RelationshipStoreError::RetirementCasConflict
                | RelationshipStoreError::PublicationCasConflict,
            ) => true,
            Self::Mailbox(error) => mailbox_changed(error),
            Self::MailboxRequest(error) => match error.as_ref() {
                crate::mailbox::requests::RequestAuthorError::Repository(error) => {
                    mailbox_changed(error)
                }
                crate::mailbox::requests::RequestAuthorError::Ticket(error) => {
                    matches!(error.as_ref(),
                    crate::mailbox::tickets::TicketIssueError::Repository(error) if mailbox_changed(error))
                }
                _ => false,
            },
            Self::Outbox(error) => match error.as_ref() {
                OutboxStoreError::Relationship(
                    RelationshipStoreError::RetirementCasConflict
                    | RelationshipStoreError::PublicationCasConflict,
                ) => true,
                OutboxStoreError::Mailbox(error) => mailbox_changed(error),
                _ => false,
            },
            _ => false,
        }
    }
}

impl From<crate::FriendIngressError> for AcceptFriendRequestError {
    fn from(error: crate::FriendIngressError) -> Self {
        Self::FriendIngress(Box::new(error))
    }
}

impl From<OutboxStoreError> for AcceptFriendRequestError {
    fn from(error: OutboxStoreError) -> Self {
        Self::Outbox(Box::new(error))
    }
}

impl From<hub_store::mailbox::MailboxError> for AcceptFriendRequestError {
    fn from(error: hub_store::mailbox::MailboxError) -> Self {
        match error {
            hub_store::mailbox::MailboxError::Outbox(error) => Self::Outbox(error),
            hub_store::mailbox::MailboxError::Relationship(error) => Self::Relationship(*error),
            error => Self::Mailbox(Box::new(error)),
        }
    }
}

impl std::fmt::Debug for AuthoredFriendRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthoredFriendRequest")
            .field("request_id", &self.request_id)
            .field("node", &self.node)
            .finish_non_exhaustive()
    }
}
