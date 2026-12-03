//! Explicit verified epoch transitions preserve complete Inner and every prior custody witness.

use super::super::{control, tickets::TicketState};
use super::*;
use hub_core::{
    bounded::BoundedVec,
    mailbox::storage_types::client_send::{ClientSendVariant, MAX_PRIOR_SEND_VARIANTS},
};

mod own;

enum Authority {
    Contact {
        peer: AccountId,
        fingerprint: [u8; 32],
    },
    Owner {
        fingerprint: [u8; 32],
        store: StoreId,
        roster: Vec<u8>,
    },
}

/// A closed authorized outer transition, bound to the installed authority and exact local row.
pub struct PreparedEpochVariant {
    key: SendKey,
    expected: u64,
    generation: u64,
    authority: Authority,
    next: ClientSendRow,
}

impl MailboxRepository<'_> {
    /// Prepares an explicit contact variant from a freshly verified installed signed ticket.
    /// A retained committed ID wins (`None`); a new ticket alone never proves custody.
    pub fn prepare_contact_epoch_variant(
        &self,
        key: SendKey,
        expected: u64,
        ticket: &TicketState,
        store: StoreId,
        now_ms: u64,
    ) -> MailboxResult<Option<PreparedEpochVariant>> {
        let generation = self.store.database_generation();
        let intent = self.load_send(key)?.ok_or(MailboxError::NotFound)?;
        if intent.row.kind == InnerKind::OWN_HISTORY || ticket.peer() != intent.row.peer {
            return Err(MailboxError::InvalidInput("contact epoch authority scope"));
        }
        let next_ticket = ticket
            .ticket()
            .decode()?
            .stores
            .as_slice()
            .iter()
            .find(|value| value.decode().is_ok_and(|value| value.store_id == store))
            .cloned()
            .ok_or(MailboxError::PendingAuthority)?;
        let next = prepare(&intent, expected, next_ticket, now_ms, false)?;
        if self.store.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(next.map(|next| PreparedEpochVariant {
            key,
            expected,
            generation,
            authority: Authority::Contact {
                peer: ticket.peer(),
                fingerprint: ticket.fingerprint(),
            },
            next,
        }))
    }

    /// Atomically installs only the prepared outer inputs; the complete Inner/seed/deadline stay exact.
    /// Metadata capacity refuses another variant without discarding any prior evidence.
    pub fn install_epoch_variant(
        &self,
        prepared: PreparedEpochVariant,
    ) -> MailboxResult<ClientSendRow> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        match &prepared.authority {
            Authority::Contact { peer, fingerprint } => {
                super::super::tickets::check_ticket_in_write(
                    &tx,
                    prepared.key.account,
                    *peer,
                    *fingerprint,
                )?
            }
            Authority::Owner {
                fingerprint,
                store,
                roster,
            } => own::check(&tx, prepared.key.account, *fingerprint, *store, roster)?,
        }
        let old = persistence::load(&tx, prepared.key)?;
        if old.generation != prepared.expected {
            return Err(MailboxError::StateChanged);
        }
        let inner = tx
            .open_table(schema::MAILBOX_SEND_INNER)?
            .get(prepared.key.encode().as_slice())?
            .map(|v| *blake3::hash(v.value()).as_bytes())
            .ok_or(MailboxError::NotFound)?;
        if old.inner_hash != Some(inner) || prepared.next.inner_hash != Some(inner) {
            return Err(MailboxError::ImmutableConflict);
        }
        let mut next = prepared.next;
        next.generation = old
            .generation
            .checked_add(1)
            .ok_or(MailboxError::Integrity("send generation"))?;
        persistence::reserve_metadata(&mut next)?;
        persistence::save(&tx, Some(&old), &next)?;
        tx.commit()?;
        Ok(next)
    }
}

fn prepare(
    intent: &SendIntent,
    expected: u64,
    next_ticket: CanonicalBytes<StoreTicket, 207>,
    now_ms: u64,
    own: bool,
) -> MailboxResult<Option<ClientSendRow>> {
    let old = &intent.row;
    if old.generation != expected {
        return Err(MailboxError::StateChanged);
    }
    if old.not_after.is_none_or(|deadline| now_ms >= deadline)
        || intent.inner.is_none()
        || matches!(
            old.phase,
            SendPhase::CANCEL_PENDING
                | SendPhase::CANCELED
                | SendPhase::EXPIRED
                | SendPhase::PROTECTION_INCOMPLETE
                | SendPhase::INTEGRITY_BLOCKED
        )
    {
        return Err(MailboxError::InvalidInput(
            "epoch variant has no live frozen work",
        ));
    }
    let next_capability = next_ticket.decode()?;
    let mut row = old.clone();
    let mut destinations = old.destinations.as_slice().to_vec();
    let encoded = destinations
        .iter_mut()
        .find(|value| {
            value.decode().is_ok_and(|value| {
                value
                    .ticket
                    .decode()
                    .is_ok_and(|value| value.store_id == next_capability.store_id)
            })
        })
        .ok_or(MailboxError::InvalidInput(
            "epoch variant adds unnamed store",
        ))?;
    let mut destination = encoded.decode()?;
    let before = destination.ticket.decode()?;
    if next_capability.epoch <= before.epoch
        || next_capability.grant_id.is_zero() != own
        || !own
            && before.grant_id == next_capability.grant_id
            && next_capability.grant_revision <= before.grant_revision
    {
        return Err(MailboxError::Stale);
    }
    if destination.has_custody()? {
        return Ok(None);
    }
    let mut prior = destination.prior.as_slice().to_vec();
    if prior.len() >= MAX_PRIOR_SEND_VARIANTS {
        // Never-brick R11: a prior variant no store can hold (never committed, never sent
        // with an uncertain answer) is no custody witness; the oldest such go first, so
        // ticket epoch changes before custody never run a message out of variants.
        let mut kept = Vec::with_capacity(prior.len());
        for encoded in prior {
            let variant = encoded.decode()?;
            if variant.committed || variant.ever_committed || variant.uncertain {
                kept.push(encoded);
            }
        }
        prior = kept;
    }
    if prior.len() >= MAX_PRIOR_SEND_VARIANTS {
        return Err(MailboxError::Capacity(MailboxPool::Metadata));
    }
    let original = destination
        .header
        .clone()
        .ok_or(MailboxError::Integrity("frozen epoch header"))?;
    let mut header = original.decode()?;
    header.epoch = next_capability.epoch;
    header.grant_id = next_capability.grant_id;
    header.copy_id = hub_crypto::mailbox::copy_id(
        &next_capability.copy_key,
        next_capability.store_id,
        old.logical_id.as_bytes(),
        old.revision,
        old.kind.code(),
    )?;
    prior.push(CanonicalBytes::from_value(&ClientSendVariant {
        ticket: destination.ticket.clone(),
        header: original,
        committed: destination.committed,
        ever_committed: destination.ever_committed,
        uncertain: destination.uncertain,
        retry_at_ms: destination.retry_at_ms,
        last_status_at_ms: destination.last_status_at_ms,
        ext: Default::default(),
    })?);
    destination.prior =
        BoundedVec::new(prior).map_err(|_| MailboxError::Capacity(MailboxPool::Metadata))?;
    destination.ticket = next_ticket;
    destination.header = Some(CanonicalBytes::from_value(&header)?);
    destination.committed = false;
    destination.ever_committed = false;
    destination.uncertain = false;
    destination.unavailable = false;
    destination.ext.unavailable_format = None;
    destination.retry_at_ms = now_ms;
    destination.last_status_at_ms = 0;
    *encoded = CanonicalBytes::from_value(&destination)?;
    row.destinations = BoundedVec::new(destinations)
        .map_err(|_| MailboxError::Integrity("epoch destination count"))?;
    if row.phase == SendPhase::FEATURE_UNAVAILABLE {
        row.phase = if row.hard_complete {
            SendPhase::HARD_COMPLETE
        } else {
            SendPhase::HARD_PENDING
        };
    }
    row.due_at_ms = next_send_due(&row)?;
    Ok(Some(row))
}

#[cfg(test)]
pub(super) mod tests;
