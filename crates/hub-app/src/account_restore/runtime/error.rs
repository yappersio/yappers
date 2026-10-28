//! Typed local restore-owner failures; no remote response implies activation.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[derive(Debug, thiserror::Error)]
/// Failure of the existing journal owner, credential unlock or local activation.
pub enum AccountRestoreError {
    /// No pending journal is available for this owner.
    #[error("no pending account restore is available")]
    Unavailable,
    /// Another restore owner still owns this account.
    #[error("an account restore owner is already running")]
    Busy,
    /// Required root/device credentials are not currently open.
    #[error("account restore credentials are locked")]
    CredentialsLocked,
    /// The local owner generation changed before admission.
    #[error("account restore owner stopped")]
    OwnerStopped,
    /// The existing shared application store refused the operation.
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    /// The existing password/vault owner refused the credential unlock.
    #[error(transparent)]
    Password(#[from] crate::AppPasswordError),
}
