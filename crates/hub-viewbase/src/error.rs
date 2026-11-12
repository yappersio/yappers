use hub_core::ids::GovernanceOpId;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceReduceError {
    /// Internal validated graph references are inconsistent; no authority is returned.
    #[error("governance graph invariant failed")]
    InternalInvariant,
    #[error("governance input exceeds limit: {actual} > {limit}")]
    InputLimit { actual: usize, limit: usize },
    #[error("governance ancestry work exceeds deterministic limit: {limit}")]
    AncestryWorkLimit { limit: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceRejectionReason {
    WrongAccount,
    InvalidCryptography,
    InvalidActivation,
    /// A removal of the activation's device generation did not see the activation.
    ActivationAfterRemoval {
        removal: GovernanceOpId,
    },
    /// Another activation of the same device generation and authorization stands.
    DuplicateActivation {
        winner: GovernanceOpId,
    },
    InvalidParent {
        parent: GovernanceOpId,
    },
    InvalidLogicalHeight {
        expected: u64,
        actual: u64,
    },
    LogicalHeightOverflow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceBufferReason {
    MissingParents(Vec<GovernanceOpId>),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("no active device remains")]
    ZeroActiveDevices,
    #[error("governance head count exceeds manifest limit: {actual} > {limit}")]
    TooManyGovernanceHeads { actual: usize, limit: usize },
    #[error("active device count exceeds manifest limit: {actual} > {limit}")]
    TooManyActiveDevices { actual: usize, limit: usize },
    #[error("device generation has unresolved conflicting authorizations")]
    ConflictingAuthorization,
    #[error("active devices reuse a signing key")]
    SigningKeyReuse,
    #[error("active devices reuse an encryption key")]
    EncryptionKeyReuse,
    #[error("active devices reuse an Iroh EndpointId")]
    IrohEndpointIdReuse,
    #[error("manifest generation exceeds u32")]
    GenerationOverflow,
    #[error("derived manifest could not be encoded")]
    Encoding,
}
