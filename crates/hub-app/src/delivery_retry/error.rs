use super::*;

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryError {
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    PeerDestination(#[from] hub_store::PeerDestinationStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    AccountView(Box<hub_store::AccountViewCheckpointStoreError>),
    #[error(transparent)]
    RebuildAccountView(Box<crate::RebuildAccountViewError>),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error("delivery retry manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error("delivery retry mailbox target is invalid")]
    InvalidMailboxTarget,
    #[error("delivery retry coordination state is unavailable")]
    CoordinationUnavailable,
    #[error("delivery retry mailbox route is stale")]
    MailboxRouteStale,
    /// Current repository/authority/ticket evidence is unavailable or changed.
    #[error(transparent)]
    MailboxRepository(Box<hub_store::mailbox_next::MailboxError>),
    /// Frozen packet authority could not be prepared without changing its artifact.
    #[error(transparent)]
    MailboxMaterialize(Box<crate::mailbox_next::send::materialize::MaterializeError>),
    /// The account's bounded setup resources could not admit work.
    #[error(transparent)]
    MailboxFetch(Box<crate::mailbox_next::fetch::FetchError>),
    /// First-contact control awaits its binding consent/state contract.
    #[error("mailbox first-contact control is pending")]
    MailboxRequestPending,
    #[error("delivery retry peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("delivery retry manifest-refresh context is invalid")]
    InvalidManifestRefreshContext,
    #[error("delivery retry packet has no renewable mailbox lifetime")]
    PacketExpired,
    #[error("delivery does not belong to the selected account route")]
    DeliveryRouteMismatch,
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
    #[error("friend packet revision authoring failed: {0}")]
    FriendPacket(Box<crate::FriendPacketAuthoringError>),
    #[error(transparent)]
    OwnedControlSource(Box<crate::AcceptFriendRequestError>),
    #[error(transparent)]
    RelationshipClosed(#[from] RelationshipDeliveryClosed),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent> for DeliveryRetryError {
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}

impl From<crate::FriendPacketAuthoringError> for DeliveryRetryError {
    fn from(error: crate::FriendPacketAuthoringError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}

impl From<hub_store::AccountViewCheckpointStoreError> for DeliveryRetryError {
    fn from(error: hub_store::AccountViewCheckpointStoreError) -> Self {
        Self::AccountView(Box::new(error))
    }
}
