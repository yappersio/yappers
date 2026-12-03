//! Typed repository failures distinguish unavailable future semantics from damage.

use hub_core::codec::{CanonicalWireError, UnknownPart};

/// A committed mailbox repository outcome or a typed failure.
pub type MailboxResult<T> = Result<T, MailboxError>;

/// Independently bounded local resources; no quota refusal proves delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPool {
    /// Exact frozen Inner bytes, at most 64 MiB.
    FrozenBytes,
    /// Materialized network intents, at most 4,096.
    FrozenItems,
    /// Send metadata, at most 16 MiB.
    Metadata,
    /// Missing-key/evidence quarantine, at most 64 MiB and 1,024 entries.
    Quarantine,
    /// One peer's share of the receive metadata (MC-2): that peer's copies wait at the store,
    /// every other peer's are received.
    PeerShare,
    /// Bounded coalesced receipt obligations.
    Receipts,
    /// Authenticated peer ticket state.
    Tickets,
    /// Current signed control and bounded restore staging.
    Control,
    /// The window of unanswered requests from others is full
    /// (`hub_core::limits::MAX_PENDING_INBOUND_REQUESTS`). Only this refusal may make room by
    /// dropping a hot source's newest request; a full control pool never does.
    RequestWindow,
    /// One bounded phone download opportunity.
    Fetch,
}

/// Failures are feature-local. Unknown current-family fields retain their bytes;
/// callers must not convert them into corruption or a Start fresh decision.
#[derive(Debug, thiserror::Error)]
pub enum MailboxError {
    /// The shared application database failed.
    #[error(transparent)]
    Store(crate::StoreError),
    /// Canonical input is malformed or contains unsupported current semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// An authenticated artifact, key or signature failed validation.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Complete account governance evidence did not establish authority.
    #[error(transparent)]
    Authority(hub_viewbase::MailboxAuthorityError),
    /// Shared live-account governance bookkeeping refused a bounded source read.
    #[error(transparent)]
    Governance(crate::GovernanceStoreError),
    /// Preparing or committing the existing history effect failed.
    #[error(transparent)]
    Archive(#[from] crate::MessageArchiveStoreError),
    /// The existing inbox dedup/replay transaction refused the packet.
    #[error(transparent)]
    Inbox(#[from] crate::InboxStoreError),
    /// The shared authoring transaction refused an outgoing packet.
    #[error(transparent)]
    Outbox(Box<crate::OutboxStoreError>),
    /// Existing relationship document quotas, authority or transaction fence refused a node.
    #[error(transparent)]
    Relationship(Box<crate::RelationshipStoreError>),
    /// Fresh intent entropy could not be obtained before beginning a write.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    /// A requested local intent, ticket or witness is absent.
    #[error("mailbox state is missing")]
    NotFound,
    /// A prepared effect lost its compare-and-set race and must be prepared again.
    #[error("mailbox state changed during preparation")]
    StateChanged,
    /// An existing frozen identity was presented with different immutable bytes.
    #[error("mailbox frozen identity conflicts")]
    ImmutableConflict,
    /// New work would exceed a bounded local pool; existing history is retained.
    #[error("mailbox local capacity exhausted: {0:?}")]
    Capacity(MailboxPool),
    /// Attended enrollment cannot add a source outside an already full root-bound pair.
    #[error("the account mailbox store pair is full")]
    StoreLimit,
    /// Local configuration cannot remove a service pin named by owned or restoring control.
    #[error("mailbox configuration removes an account service pin")]
    ConfigurationInUse,
    /// A caller supplied an inconsistent local object; the reason contains no secrets.
    #[error("invalid mailbox input: {0}")]
    InvalidInput(&'static str),
    /// An understood stored row violates a local invariant; preserve its evidence.
    #[error("mailbox state integrity failure: {0}")]
    Integrity(&'static str),
    /// A future field or kind is retained without granting effects.
    #[error("mailbox state requires unsupported semantics: {0:?}")]
    Unsupported(UnknownPart),
    /// Required current authority evidence has not yet been established.
    #[error("mailbox authority evidence is pending")]
    PendingAuthority,
    /// Two equal-revision authenticated control decisions disagree.
    #[error("mailbox control conflict")]
    Conflict,
    /// A supplied decision is below a retained authenticated floor.
    #[error("mailbox control is stale")]
    Stale,
}

store_error_from_redb!(MailboxError);

impl From<crate::GovernanceStoreError> for MailboxError {
    fn from(error: crate::GovernanceStoreError) -> Self {
        match error {
            crate::GovernanceStoreError::Store(error) => error.into(),
            crate::GovernanceStoreError::Canonical(error) => Self::Canonical(error),
            error => Self::Governance(error),
        }
    }
}

impl From<crate::RelationshipStoreError> for MailboxError {
    fn from(error: crate::RelationshipStoreError) -> Self {
        match error {
            crate::RelationshipStoreError::Store(error) => error.into(),
            error => Self::Relationship(Box::new(error)),
        }
    }
}

impl From<crate::StoreError> for MailboxError {
    fn from(error: crate::StoreError) -> Self {
        match error {
            crate::StoreError::UnknownBody(part) => Self::Unsupported(part),
            error => Self::Store(error),
        }
    }
}

impl From<hub_viewbase::MailboxAuthorityError> for MailboxError {
    fn from(error: hub_viewbase::MailboxAuthorityError) -> Self {
        match error {
            hub_viewbase::MailboxAuthorityError::Canonical(error) => Self::Canonical(error),
            error => Self::Authority(error),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Unsupported account semantics never acquire the classification of damaged storage.
    use super::*;

    #[test]
    fn retained_future_account_semantics_are_feature_local_and_never_storage_damage() {
        for part in [UnknownPart::CriticalField(3), UnknownPart::Kind(9)] {
            assert!(
                matches!(MailboxError::from(crate::StoreError::UnknownBody(part)), MailboxError::Unsupported(actual) if actual == part)
            );
        }
        assert!(matches!(
            MailboxError::from(crate::StoreError::Corrupt("damaged index")),
            MailboxError::Store(crate::StoreError::Corrupt("damaged index"))
        ));
    }
}
