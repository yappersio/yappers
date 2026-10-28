//! Live first contact carries the exact mailbox consent artifact (I15, I21).
//! Shape validation performs no signature, latest-authority or consent mutation.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::{
    codec::{CanonicalBytes, WireBody, extensions},
    mailbox_next::{mailbox_body, request::RequestPlain},
    message::MessageType,
    request_work::RequestWork,
};

extensions! {
    /// Live-only admission work; changing it never changes the signed request node.
    pub struct FriendRequestBodyExtensions {
        /// Existing sender/recipient-bound proof-of-work nonce, ignorable field 2.
        2 => work: RequestWork,
    }
}

mailbox_body! {
    /// Exact signed request carried live on `/hub/friend-request/1`.
    /// Missing provenance stays decodable but is never admitted as first contact.
    FriendRequestBody, max=crate::limits::FRIEND_REQUEST_BODY_BYTES,
    ext=64, ext_type=FriendRequestBodyExtensions, {
        /// Canonical RequestPlain, byte-identical to its offline request copies.
        request: CanonicalBytes<RequestPlain, 3591>,
    }
}

impl WireBody for FriendRequestBody {
    const MESSAGE_TYPE: MessageType = MessageType::FriendRequest;
}

impl std::fmt::Debug for FriendRequestBody {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendRequestBody")
            .finish_non_exhaustive()
    }
}
