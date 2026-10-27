//! Typed, bounded mailbox transport failures; payloads and exporter secrets stay redacted.

use hub_core::{
    codec::CanonicalWireError,
    frame::FrameError,
    mailbox_next::{error::ErrorCode, ops::FrameKind},
};

/// A transport, framing, response-binding or explicit service refusal.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The shared Hub dial path refused or could not establish the connection.
    #[error("mailbox connection failed")]
    Connect(#[from] crate::HubConnectError),
    /// The authenticated byte-transport stream failed.
    #[error("mailbox stream transport failed")]
    Transport(#[from] crate::ScopedLinkError),
    /// Bounded asynchronous byte I/O failed.
    #[error("mailbox frame I/O failed")]
    Io(#[from] std::io::Error),
    /// The existing house frame header is invalid.
    #[error("mailbox frame header is invalid")]
    Frame(#[from] FrameError),
    /// A canonical body is malformed or unsupported.
    #[error("mailbox canonical body failed validation")]
    Canonical(#[from] CanonicalWireError),
    /// Exporter context construction failed.
    #[error("mailbox session binding failed")]
    Crypto(#[from] hub_crypto::CryptoError),
    /// A whole frame, reply sequence or EOF exceeded its fixed deadline.
    #[error("mailbox frame deadline elapsed")]
    Timeout,
    /// A large frame made less than the required progress after the grace period.
    #[error("mailbox frame progress is below the minimum rate")]
    Progress,
    /// A bounded buffer, connection or active-request allowance is full.
    #[error("mailbox transport capacity is exhausted")]
    Capacity,
    /// Request identities must be nonzero and distinct while active on the connection.
    #[error("mailbox request identity is zero or already active")]
    RequestIdentity,
    /// Kind, ID, sequence, count or EOF does not match the exact outstanding request.
    #[error("mailbox response does not match its request")]
    UnexpectedReply,
    /// No authenticated reader exists, or a different reader already owns this session.
    #[error("mailbox reader authentication is required or differs")]
    Authentication,
    /// A future response conveys no understood success.
    #[error("mailbox response requires a newer implementation")]
    Unsupported,
    /// A valid bounded ErrorReply; never interpreted as acceptance.
    #[error("mailbox refused the request: {code:?}")]
    Refused {
        /// Scoped error family returned by the service.
        code: ErrorCode,
        /// Bounded retry hint; never an expiry or work demand by itself.
        retry_after_ms: u32,
        /// Reserved; current services emit zero. Reconcile using a fresh Auth reply.
        current_revision: u64,
        /// Related raw operation only for Unsupported.
        unsupported_kind: FrameKind,
    },
}

/// Internal service failures; protocol refusals are explicit ErrorReply frames.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// Exact prepared response bytes exceed a scoped transport allowance.
    #[error("mailbox response byte capacity is exhausted")]
    Capacity,
    /// The bounded service is shutting down or cannot schedule work.
    #[error("mailbox service is shutting down")]
    Shutdown,
    /// A service result could not be represented by its promised response contract.
    #[error("mailbox service produced an invalid response")]
    InvalidResponse,
}
