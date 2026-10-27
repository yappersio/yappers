//! Independent friend-history transport. Root/endpoint proof precedes every lookup;
//! only a complete verified closure escapes the client. A bad stream leaves its link usable.
#![deny(warnings)]
#![deny(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod client;
mod framing;
mod handler;
mod pages;
mod reader;
mod response;
pub use client::FriendRecoveryClient;
pub use handler::FriendRecoveryHandler;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalWireError, encode_canonical_body},
    friend_recovery::{FriendRecoveryFrame, FriendRecoveryKind, RecoveryReadRequest},
    ids::AccountId,
};
pub use pages::{RecoveryReadPageSource, RecoveryReadPages};
pub use reader::{FetchedRecoveryClosure, RecoveryReadError};
pub use response::FriendRecoveryResponse;
use std::future::Future;

#[cfg(test)]
mod tests;

/// Whole response frame budget, including snapshot, pages and house headers.
pub const MAX_FRIEND_RECOVERY_BYTES: usize = hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES;

/// A root proof already verified against the stream's actual endpoints and frame ID.
/// Only the handler constructs this capability, after rejecting cursors and own-account reads.
pub struct VerifiedFriendRecoveryRead(RecoveryReadRequest);
impl VerifiedFriendRecoveryRead {
    /// Exact root-authorized request; raw routing and future fields remain intact.
    pub fn request(&self) -> &RecoveryReadRequest {
        &self.0
    }
    /// Transfers the verified request into bounded synchronous account lookup work.
    pub fn into_request(self) -> RecoveryReadRequest {
        self.0
    }
}

/// Existing friend-held history lookup after proof verification, with no mailbox custody role.
pub trait FriendRecoveryService: Send + Sync + std::fmt::Debug + 'static {
    /// Serving account; requests for this account are rejected before lookup.
    fn local_account(&self) -> AccountId;
    /// Looks up one exact immutable closure. Busy work returns a terminal refusal.
    fn read(
        &self,
        request: VerifiedFriendRecoveryRead,
    ) -> impl Future<Output = Result<FriendRecoveryResponse, FriendRecoveryServiceError>> + Send;
}

/// Service-local failure; no variant closes other streams or discloses held history.
#[derive(Debug, thiserror::Error)]
pub enum FriendRecoveryServiceError {
    /// Bounded worker/resource admission is currently unavailable.
    #[error("friend history worker unavailable")]
    Busy,
    /// The prepared snapshot, pages or declared byte count violates its contract.
    #[error("friend history service produced an invalid response")]
    InvalidResponse,
}

fn frame<T: CanonicalBody>(
    kind: FriendRecoveryKind,
    request_id: [u8; 16],
    value: &T,
) -> Result<FriendRecoveryFrame, CanonicalWireError> {
    let bytes = encode_canonical_body(value)?;
    let actual = bytes.len();
    Ok(FriendRecoveryFrame {
        kind,
        request_id,
        payload: BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
            body_name: T::BODY_NAME,
            actual,
            max: hub_core::friend_recovery::RECOVERY_READ_PAGE_BYTES,
        })?,
        ext: Default::default(),
    })
}
