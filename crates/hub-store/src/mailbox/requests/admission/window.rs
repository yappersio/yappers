//! The existing inbound limit counts fresh projected peers, never staged controls.
use super::*;

/// Maximum projected incoming requests awaiting a local decision.
pub const MAX_PENDING_INBOUND_REQUESTS: usize = 128;
#[cfg(test)]
mod tests;

pub(super) fn has_room(checkpoint: &ValidatedAccountViewCheckpoint, peer: AccountId) -> bool {
    checkpoint.pending_inbound_slots() < MAX_PENDING_INBOUND_REQUESTS
        || checkpoint
            .checkpoint()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == peer
                    && matches!(
                        contact.state,
                        ContactState::PENDING | ContactState::ACCEPTED
                    )
            })
}
