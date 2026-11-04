//! A signed provider replacement may move unsaved work without reauthoring a message.
use super::*;
use hub_core::{bounded::BoundedVec, mailbox::copy::Wake};
#[cfg(test)]
mod tests;

impl MailboxRepository<'_> {
    /// Replaces only outer destinations of contact sends with no positive storage evidence.
    /// Complete Inner, logical ID, original deadline and deterministic seed remain unchanged.
    pub fn retarget_unsaved_send(
        &self,
        key: SendKey,
        ticket: &super::super::tickets::TicketState,
        now_ms: u64,
    ) -> MailboxResult<ClientSendRow> {
        let tx = crate::durable_write(&self.store.database())?;
        super::super::tickets::check_ticket_in_write(
            &tx,
            key.account,
            ticket.peer(),
            ticket.fingerprint(),
        )?;
        let old = persistence::load(&tx, key)?;
        let current = ticket.ticket().decode()?;
        let revision = current.ext.provider_revision.unwrap_or(0);
        if old.peer != ticket.peer() || old.kind == InnerKind::OWN_HISTORY {
            return Err(MailboxError::InvalidInput("provider replacement scope"));
        }
        if old.hard_complete
            || old.progress != DeliveryProgress::SENDING
            || now_ms >= send_deadline(&old)
            || matches!(
                old.phase,
                SendPhase::CANCELED
                    | SendPhase::CANCEL_PENDING
                    | SendPhase::EXPIRED
                    | SendPhase::INTEGRITY_BLOCKED
            )
            || revision <= old.ext.provider_revision.unwrap_or(0)
        {
            return Ok(old);
        }
        let mut before = std::collections::BTreeSet::new();
        let mut wake = Wake::NONE;
        for value in old.destinations.as_slice() {
            let d = value.decode()?;
            // Historical custody stays final even when a later Status says Gone.
            if d.ever_committed
                || d.has_custody()?
                || d.prior
                    .as_slice()
                    .iter()
                    .any(|v| v.decode().map_or(true, |v| v.ever_committed))
            {
                return Ok(old);
            }
            before.insert(d.ticket.decode()?.store_id);
            if let Some(header) = d.header {
                wake = header.decode()?.wake;
            }
        }
        let capabilities = ticket.stores()?;
        if before == capabilities.iter().map(|t| t.store_id).collect()
            && old.destinations.as_slice().iter().any(|destination| {
                destination.decode().is_ok_and(|destination| {
                    destination.ticket.decode().is_ok_and(|before| {
                        capabilities.iter().any(|after| {
                            after.store_id == before.store_id && after.epoch != before.epoch
                        })
                    })
                })
            })
        {
            // Ordinary Reset keeps its existing prior-copy evidence and epoch reducer.
            return Ok(old);
        }
        if old
            .destinations
            .as_slice()
            .iter()
            .map(|destination| destination.decode()?.ticket.decode())
            .collect::<Result<Vec<_>, _>>()?
            == capabilities
        {
            let mut next = old.clone();
            next.ext.provider_revision = Some(revision);
            next.generation = old
                .generation
                .checked_add(1)
                .ok_or(MailboxError::Integrity("send generation"))?;
            persistence::reserve_metadata(&mut next)?;
            persistence::save(&tx, Some(&old), &next)?;
            tx.commit()?;
            return Ok(next);
        }
        let mut next = old.clone();
        let mut destinations = Vec::new();
        for cap in capabilities {
            let mut d = ClientSendDestination {
                ticket: CanonicalBytes::from_value(&cap)?,
                header: None,
                committed: false,
                ever_committed: false,
                uncertain: false,
                unavailable: false,
                retry_at_ms: now_ms,
                last_status_at_ms: 0,
                incarnation: [0; 16],
                prior: BoundedVec::new(Vec::new())
                    .map_err(|_| MailboxError::Integrity("provider variants"))?,
                ext: Default::default(),
            };
            if let Some(deadline) = old.not_after {
                let inner = tx
                    .open_table(schema::MAILBOX_SEND_INNER)?
                    .get(key.encode().as_slice())?
                    .ok_or(MailboxError::NotFound)?
                    .value()
                    .to_vec();
                d.header = Some(CanonicalBytes::from_value(&frozen::header(
                    &old,
                    &cap,
                    deadline,
                    wake,
                    inner.len(),
                )?)?);
            }
            destinations.push(CanonicalBytes::from_value(&d)?);
        }
        next.destinations =
            BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("provider count"))?;
        next.ext.provider_revision = Some(revision);
        next.phase = SendPhase::HARD_PENDING;
        next.soft_pending = 0;
        next.due_at_ms = now_ms;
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
