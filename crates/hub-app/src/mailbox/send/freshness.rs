//! Authenticated store-image changes schedule reconciliation without erasing custody evidence.

use super::*;
use hub_core::{bounded::BoundedVec, codec::CanonicalBytes};

/// Persist this reducer result before scheduling the returned control work.
pub struct StoreFreshness {
    /// Updated local image identity and any immediate hard-work Status requirement.
    pub row: ClientSendRow,
    /// Contact writers refresh authenticated tickets; owners replay their own current control.
    pub reconcile: Option<Reconcile>,
}

/// Observes a fresh authenticated Auth/Describe result and the caller's control-cache comparison.
///
/// `control_changed` means the authenticated revision/digest differs from the
/// current cached control image. It never authorizes changing a frozen ticket,
/// header, Inner, deadline or seed. A changed image is not evidence of Gone.
pub fn observe_store_freshness(
    row: &ClientSendRow,
    store: StoreId,
    incarnation: [u8; 16],
    control_changed: bool,
    now_ms: u64,
) -> MailboxResult<StoreFreshness> {
    let mut next = row.clone();
    let mut destinations = Vec::new();
    let mut found = false;
    let mut reconcile = false;
    for bytes in row.destinations.as_slice() {
        let mut destination = bytes.decode()?;
        if destination.ticket.decode()?.store_id == store {
            found = true;
            let changed = control_changed
                || destination.incarnation != [0; 16] && destination.incarnation != incarnation;
            destination.incarnation = incarnation;
            if changed && !terminal(row) && row.phase != SendPhase::CANCEL_PENDING {
                reconcile = true;
                if !row.hard_complete && destination.committed {
                    // Force a scoped Status now, without treating the new image
                    // as proof that either a body or its tombstone disappeared.
                    destination.uncertain = true;
                    destination.retry_at_ms = now_ms;
                }
                if !row.hard_complete {
                    let mut prior = Vec::new();
                    for bytes in destination.prior.as_slice() {
                        let mut variant = bytes.decode()?;
                        if variant.committed {
                            variant.uncertain = true;
                            variant.retry_at_ms = now_ms;
                        }
                        prior.push(CanonicalBytes::from_value(&variant)?);
                    }
                    destination.prior = BoundedVec::new(prior)
                        .map_err(|_| MailboxError::Integrity("prior variant count"))?;
                }
            }
        }
        destinations.push(CanonicalBytes::from_value(&destination)?);
    }
    if !found {
        return Err(MailboxError::InvalidInput("freshness from unnamed store"));
    }
    next.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("destination count"))?;
    next.due_at_ms = hub_store::mailbox::send_intent::next_send_due(&next)?;
    Ok(StoreFreshness {
        row: next,
        reconcile: reconcile.then_some(if row.kind == InnerKind::OWN_HISTORY {
            Reconcile::OwnerControl
        } else {
            Reconcile::Ticket
        }),
    })
}

#[cfg(test)]
mod tests;
