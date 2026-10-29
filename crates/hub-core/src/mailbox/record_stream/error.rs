//! Typed framing failures stay distinct from caller-owned staging failures.

use crate::codec::{CanonicalChildIoError, CanonicalWireError};
use std::convert::Infallible;

/// Recovery/authority plaintext framing failed before any state may be installed.
#[derive(Debug, thiserror::Error)]
pub enum RecordFramingError {
    /// A bounded CB prefix/body failed house validation or I/O.
    #[error(transparent)]
    Child(#[from] CanonicalChildIoError),
    /// A canonical body is malformed or requires unknown semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The underlying plaintext stream failed during final EOF validation.
    #[error("record plaintext stream I/O failed")]
    Io(#[from] std::io::Error),
    /// Declared or observed governance bytes/operations exceed existing ceilings.
    #[error("governance stream exceeds its bounds")]
    Bounds,
    /// Page indices, last flags or declared page count do not match the stream.
    #[error("governance stream pagination does not match")]
    Pagination,
    /// Exact encoded page bytes or their BLAKE3 commitment do not match the start.
    #[error("governance stream commitment does not match")]
    Commitment,
    /// Bytes remain after the declared canonical stream.
    #[error("record plaintext stream has trailing bytes")]
    Trailing,
}

/// Either framing or the caller's staging operation failed; neither grants authority.
#[derive(Debug, thiserror::Error)]
pub enum RecordStreamError<E = Infallible> {
    /// Framing, canonical-body, bound, commitment or underlying read failure.
    #[error(transparent)]
    Framing(#[from] RecordFramingError),
    /// The caller could not stage one complete canonical governance page.
    #[error("record governance staging failed")]
    Stage(#[source] E),
}
