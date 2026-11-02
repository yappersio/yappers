//! Status from an earlier epoch updates only its exact retained copy identity.

use super::*;
use hub_core::{bounded::BoundedVec, mailbox::ids::CopyId};

/// Authenticated Status outcome for one previously transmitted outer identity.
#[derive(Clone, Copy, Debug)]
pub enum VariantEvidence {
    /// The old body or tombstone still wins; no replacement copy is needed.
    Committed {
        /// Corrected observation time.
        observed_at_ms: u64,
    },
    /// Neither the old body nor its tombstone remains.
    Gone {
        /// Corrected observation time.
        observed_at_ms: u64,
    },
    /// A lost Status result remains bounded retry work for that old ID.
    Uncertain {
        /// Corrected bounded retry deadline.
        retry_at_ms: u64,
    },
}

/// Folds a prior-ID result without replacing current headers or reopening latched completion.
pub fn reduce_variant_evidence(
    old: &ClientSendRow,
    store: StoreId,
    copy: CopyId,
    evidence: VariantEvidence,
) -> MailboxResult<ClientSendRow> {
    let mut row = old.clone();
    let mut found = false;
    let mut destinations = Vec::new();
    for (index, bytes) in old.destinations.as_slice().iter().enumerate() {
        let mut destination = bytes.decode()?;
        if destination.ticket.decode()?.store_id == store {
            let mut prior = Vec::new();
            for bytes in destination.prior.as_slice() {
                let mut variant = bytes.decode()?;
                if variant.header.decode()?.copy_id == copy {
                    found = true;
                    match evidence {
                        VariantEvidence::Committed { observed_at_ms } => {
                            variant.committed = true;
                            variant.ever_committed = true;
                            variant.uncertain = false;
                            variant.last_status_at_ms = observed_at_ms;
                            variant.retry_at_ms = observed_at_ms;
                            row.soft_pending &= !(1_u8 << index);
                            if row.progress == DeliveryProgress::SENDING {
                                row.progress = DeliveryProgress::SENT;
                            }
                        }
                        VariantEvidence::Gone { observed_at_ms } => {
                            variant.committed = false;
                            variant.uncertain = false;
                            variant.last_status_at_ms = observed_at_ms;
                            variant.retry_at_ms = observed_at_ms;
                        }
                        VariantEvidence::Uncertain { retry_at_ms } => {
                            variant.uncertain = true;
                            variant.retry_at_ms = retry_at_ms;
                        }
                    }
                }
                prior.push(CanonicalBytes::from_value(&variant)?);
            }
            destination.prior = BoundedVec::new(prior)
                .map_err(|_| MailboxError::Integrity("prior variant count"))?;
        }
        destinations.push(CanonicalBytes::from_value(&destination)?);
    }
    if !found {
        return Err(MailboxError::InvalidInput(
            "Status for unrecorded prior copy",
        ));
    }
    row.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("destination count"))?;
    evidence::finish_evidence(&mut row)?;
    Ok(row)
}

impl MailboxRepository<'_> {
    /// Applies a network result using the exact ID sent with its request. A late
    /// reply after an epoch transition updates the retained old variant, never
    /// an unrelated new copy. The shared reducer retains positive UI evidence.
    pub fn apply_copy_evidence(
        &self,
        key: SendKey,
        copy: CopyId,
        evidence: SendEvidence,
    ) -> MailboxResult<ClientSendRow> {
        let (store, prior_evidence) = match evidence {
            SendEvidence::StoreCommitted {
                store,
                observed_at_ms,
            } => (store, VariantEvidence::Committed { observed_at_ms }),
            SendEvidence::StoreGone {
                store,
                observed_at_ms,
            } => (store, VariantEvidence::Gone { observed_at_ms }),
            SendEvidence::Uncertain { store, retry_at_ms } => {
                (store, VariantEvidence::Uncertain { retry_at_ms })
            }
            SendEvidence::Device { .. } => {
                return Err(MailboxError::InvalidInput(
                    "copy evidence requires a store result",
                ));
            }
        };
        let tx = crate::durable_write(&self.store.database())?;
        let old = persistence::load(&tx, key)?;
        let destination = old
            .destinations
            .as_slice()
            .iter()
            .map(|value| value.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|value| {
                value
                    .ticket
                    .decode()
                    .is_ok_and(|value| value.store_id == store)
            })
            .ok_or(MailboxError::InvalidInput(
                "copy evidence from unnamed store",
            ))?;
        let prior = destination.prior.as_slice().iter().any(|value| {
            value.decode().is_ok_and(|value| {
                value
                    .header
                    .decode()
                    .is_ok_and(|value| value.copy_id == copy)
            })
        });
        let next = if prior {
            reduce_variant_evidence(&old, store, copy, prior_evidence)?
        } else if destination
            .header
            .as_ref()
            .is_some_and(|value| value.decode().is_ok_and(|value| value.copy_id == copy))
        {
            reduce_evidence(&old, evidence)?
        } else {
            return Err(MailboxError::InvalidInput(
                "result names an unrecorded copy",
            ));
        };
        let next = transition_send_in_write(&tx, key, old.generation, &next)?;
        tx.commit()?;
        Ok(next)
    }

    /// Commits a verified prior Status outcome under the same immutable/evidence checks as current work.
    pub fn apply_variant_evidence(
        &self,
        key: SendKey,
        store: StoreId,
        copy: CopyId,
        evidence: VariantEvidence,
    ) -> MailboxResult<ClientSendRow> {
        let tx = crate::durable_write(&self.store.database())?;
        let old = persistence::load(&tx, key)?;
        let next = reduce_variant_evidence(&old, store, copy, evidence)?;
        let next = transition_send_in_write(&tx, key, old.generation, &next)?;
        tx.commit()?;
        Ok(next)
    }
}
