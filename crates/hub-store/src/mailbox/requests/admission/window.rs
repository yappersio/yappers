//! The existing inbound limit counts fresh projected peers, never staged controls.
use super::*;

/// Maximum projected incoming requests awaiting a local decision.
pub const MAX_PENDING_INBOUND_REQUESTS: usize = 128;
#[cfg(test)]
mod tests;

pub(super) fn has_room(checkpoint: &ValidatedAccountViewCheckpoint, peer: AccountId) -> bool {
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
    checkpoint.pending_inbound_slots() < MAX_PENDING_INBOUND_REQUESTS
}
