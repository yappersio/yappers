//! The existing inbound limit counts fresh projected peers, never staged controls.
use super::*;

/// Maximum projected incoming requests awaiting a local decision. Owner 2026-11-22: a receiver
/// has no request budget of its own, so the window is a storage bound on unanswered strangers'
/// requests, far above what a popular person leaves unanswered (each one is a relationship row,
/// counted inside `MAX_RELATIONSHIP_PEERS`), never a rate.
pub const MAX_PENDING_INBOUND_REQUESTS: usize = 4_096;
#[cfg(test)]
mod tests;

pub(super) fn has_room(checkpoint: &ValidatedAccountViewCheckpoint, peer: AccountId) -> bool {
    has_room_within(checkpoint, peer, MAX_PENDING_INBOUND_REQUESTS)
}

/// [`has_room`] under a window of `window` pending requests.
fn has_room_within(
    checkpoint: &ValidatedAccountViewCheckpoint,
    peer: AccountId,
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
            return false;
        }
    }
    checkpoint.pending_inbound_slots() < window
}
