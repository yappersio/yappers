//! Typed opportunity failures and bounded Settings-only store diagnostics.

/// A local opportunity failure; no variant proves persistence or delivery.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// Another trigger already owns this account's opportunity.
    #[error("mailbox fetch already active")]
    Busy,
    /// Store identities, roles or signed endpoint bindings are inconsistent.
    #[error("mailbox fetch identity mismatch")]
    Identity,
    /// The remote replay floor fences the carried root-approved roster.
    #[error("mailbox slot enrollment is fenced by current control")]
    ControlFenced,
    /// The remaining complete-wire allowance cannot cover another operation.
    #[error("mailbox fetch allowance exhausted")]
    Budget,
    /// The shared setup/fetch deadline elapsed before another operation could complete.
    #[error("mailbox fetch opportunity deadline elapsed")]
    Deadline,
    /// A response violated its request ordinal/count/identity binding.
    #[error("mailbox fetch response binding failed")]
    Protocol,
    /// A shared local synchronization guard failed.
    #[error("mailbox fetch coordinator unavailable")]
    Poisoned,
    /// Current response bytes are malformed or require unknown semantics.
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    /// The transport refused or could not finish this operation.
    #[error(transparent)]
    Client(#[from] hub_net::protocols::mailbox::ClientError),
    /// A configured service did not authenticate its current transport description.
    #[error(transparent)]
    Description(#[from] hub_net::mailbox_probe::DescriptionError),
    /// Durable receive/evidence work could not be committed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// A fresh nonzero request identity could not be obtained.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}

impl FetchError {
    /// Transient failures can continue inside the receiver's finite foreground series.
    pub(crate) fn network_retry_after_ms(&self) -> Option<u64> {
        use hub_net::protocols::mailbox::ClientError;
        match self {
            Self::Deadline
            | Self::Client(
                ClientError::Connect(_)
                | ClientError::Transport(_)
                | ClientError::Io(_)
                | ClientError::Timeout
                | ClientError::Capacity,
            ) => Some(1000),
            Self::Client(ClientError::Refused { retry_after_ms, .. }) if *retry_after_ms > 0 => {
                Some(u64::from(*retry_after_ms).max(1000))
            }
            _ => None,
        }
    }
}

/// Why one destination could not complete its bounded turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchIssueKind {
    /// Timeout, transport failure or a scoped store refusal.
    Unavailable,
    /// Current-family bytes require a newer interpreter; retained without effects.
    Unsupported,
    /// Malformed or inconsistent response; other entries/stores may continue.
    Invalid,
    /// Local capacity paused new body downloads.
    Capacity,
}

/// Settings-only store-local observation; not a delivery state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchIssue {
    /// Pinned store associated with this attempt.
    pub store: hub_core::mailbox::ids::StoreId,
    /// Bounded diagnostic category without private packet data.
    pub kind: FetchIssueKind,
}
