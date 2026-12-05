//! Mailbox transport over the existing Hub endpoint and frame boundary.
//! No account policy or persistence is owned here; every application success follows
//! the service's durable result, and one bad stream never closes a healthy session.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod authenticated;
mod binding;
mod client;
mod error;
pub mod framing;
mod handler;
mod operations;
mod policy;
mod reader;
mod session;

pub use authenticated::{
    AUTHENTICATED_ENDPOINT_TTL, AUTHENTICATED_ENDPOINTS_MAX, Authenticated, AuthenticatedEndpoints,
};
pub use binding::SessionBinding;
pub use client::MailboxClient;
pub use error::{ClientError, ServiceError};
pub use framing::{ReceiveBudget, ReceivedFrames};
pub use handler::{
    MailboxHandler, MailboxService, RequestReceiveGuard, RequestResources, ResponseContext,
    ServiceRequest, ServiceResponse,
};
pub use reader::{AUTH_REPLY_WIRE_BYTES, AuthenticatedReader};
pub use session::MailboxSession;

/// Stream-local resource refusal. Maps to RetryLater without evicting a healthy
/// pooled connection; this code belongs only to the mailbox ALPN.
pub const BACKPRESSURE_CODE: u32 = 0x4d42_0001;

#[cfg(test)]
mod tests;
