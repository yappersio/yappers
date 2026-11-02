//! Construction failures are local configuration/runtime errors, never wire refusals.

use hub_mailbox_store::StoreError;

/// Invalid bounded service routing configuration.
#[derive(Debug, thiserror::Error)]
pub enum ServiceConfigError {
    /// Region labels are at most 32 UTF-8 bytes.
    #[error("mailbox region label exceeds 32 bytes")]
    Region,
    /// There are at most four advertised relay routes.
    #[error("mailbox relay count exceeds four")]
    RelayCount,
    /// Each advertised relay route is at most 512 bytes.
    #[error("mailbox relay route exceeds 512 bytes")]
    Relay,
    /// The descriptor relay hint is at most 256 bytes.
    #[error("mailbox relay hint exceeds 256 bytes")]
    RelayHint,
}

/// Service startup failed before any listener was installed.
#[derive(Debug, thiserror::Error)]
pub enum ServiceStartError {
    /// Configured keys differ from the durable store's identity pins.
    #[error("mailbox service identity differs from its store")]
    Identity,
    /// A wall/monotonic clock sample is unavailable.
    #[error("mailbox service clock is unavailable")]
    Clock,
    /// A current Tokio runtime is required for bounded service workers.
    #[error("mailbox service requires a current Tokio runtime")]
    MissingRuntime,
    /// Opening service state or its signed descriptor failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}
