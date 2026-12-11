//! The existing inbound limit counts fresh projected peers, never staged controls.
use super::*;
use hub_core::ids::FriendRequestId;

/// Maximum projected incoming requests awaiting a local decision: their own window beside the
/// user's friend slots (`hub_core::limits::MAX_RELATIONSHIP_ROWS`), never a rate.
pub use hub_core::limits::MAX_PENDING_INBOUND_REQUESTS;
#[cfg(test)]
mod tests;

pub(super) fn has_room(
    checkpoint: &ValidatedAccountViewCheckpoint,
    peer: AccountId,
    incoming: FriendRequestId,
) -> bool {
    has_room_within(checkpoint, peer, incoming, MAX_PENDING_INBOUND_REQUESTS)
}

/// [`has_room`] under a window of `window` pending requests.
fn has_room_within(
    checkpoint: &ValidatedAccountViewCheckpoint,
    peer: AccountId,
    incoming: FriendRequestId,
    window: usize,
) -> bool {
    let existing = checkpoint
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer);
    if let Some(contact) = existing {
        if contact.state == ContactState::ACCEPTED {
            return true;
        }
        if contact.state == ContactState::PENDING && checkpoint.has_pending_inbound(peer) {
            // A different request from the same sender is newer consent that supersedes the
            // pending one -- a block or unblock on the sender's devices ended its old request
            // privately, so this receiver's row can only be replaced by the renewed request.
            // The projection shows the newest pending request only, so the replacement adds no
            // pending slot; the same identity is the row already counted here.
            return contact.request_id != Some(incoming);
        }
    } else if checkpoint.has_pending_inbound(peer) {
        // REL-22: a stranger's pair with nothing of the user's (its request withdrawn or its
        // direction denied) holds its window place already; its new request takes that place.
        return true;
    }
    checkpoint.pending_inbound_slots() < window
}
