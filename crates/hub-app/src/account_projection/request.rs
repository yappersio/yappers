//! Request display comes only from the selected, validated requested node: a pending
//! contact's, and an accepted one's until its signed profile card arrives (#200: the request
//! carried the name, so the accepted friend never shows a placeholder). The node is durable
//! relationship evidence, kept after the acceptance. Request photos remain deferred; no packet
//! lane or preview cache is consulted.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::{AccountId, AccountPeerProfile, AccountProjectionError, ContactView, HubApp};

/// Reads display data from the exact requested node already selected by the projection.
pub(super) fn request_profile(
    app: &HubApp,
    local_account: AccountId,
    contact: &ContactView,
) -> Result<Option<AccountPeerProfile>, AccountProjectionError> {
    let Some(requested) = contact
        .requested
        .as_ref()
        .filter(|requested| requested.event_account == contact.peer_account)
    else {
        return Ok(None);
    };
    let request = app
        .store()
        .relationships()
        .requested_node(local_account, contact.peer_account, requested.event_id)?
        .ok_or(AccountProjectionError::RequestPreviewUnavailable)?
        .decode()
        .map_err(|_| AccountProjectionError::RequestPreviewInvalid)?;
    if request.sender != contact.peer_account
        || request.recipient != local_account
        || Some(hub_core::ids::FriendRequestId::from_bytes(
            request.request_id,
        )) != contact.request_id
    {
        return Err(AccountProjectionError::RequestPreviewInvalid);
    }
    Ok(Some(AccountPeerProfile {
        display_name: std::str::from_utf8(request.name.as_slice())
            .map_err(|_| AccountProjectionError::RequestPreviewInvalid)?
            .to_owned(),
        about: None,
        status: None,
        has_avatar: false,
        photo_hash: None,
        banner: None,
        automated: false,
        ai_operated: false,
        revision: None,
        accepts_pokes: false,
    }))
}
