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
    pub intent: hub_core::mailbox_next::storage_types::client_request::ClientRequestIntent,
    /// Rebuilt current local account projection after the document commit.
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
    Mailbox(Box<hub_store::mailbox_next::MailboxError>),
    /// The pending node belongs to another creating device; it creates no resend intent here.
    #[error("this friend request is already pending")]
    RequestOwnedBySibling,
    /// Exact R committed, but the current projection could not select its pending node.
    #[error("the committed friend request view is unavailable")]
    AuthoredRequestViewMissing {
        /// Exact committed requested-node identity.
        node: RelationshipEventId,
    },
    /// Current R/capability composition refused a missing or changed authority source.
    #[error(transparent)]
    MailboxRequest(Box<crate::mailbox_next::requests::RequestAuthorError>),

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

impl From<crate::mailbox_next::requests::RequestAuthorError> for AcceptFriendRequestError {
    fn from(error: crate::mailbox_next::requests::RequestAuthorError) -> Self {
        Self::MailboxRequest(Box::new(error))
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

impl From<hub_store::mailbox_next::MailboxError> for AcceptFriendRequestError {
    fn from(error: hub_store::mailbox_next::MailboxError) -> Self {
        match error {
            hub_store::mailbox_next::MailboxError::Outbox(error) => Self::Outbox(error),
            hub_store::mailbox_next::MailboxError::Relationship(error) => {
                Self::Relationship(*error)
            }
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
