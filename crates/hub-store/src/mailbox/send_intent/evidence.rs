//! Monotonic evidence updates, shared by send completion and atomic receipt admission.
use super::*;
use hub_core::bounded::BoundedVec;
use redb::WriteTransaction;

/// Already authenticated evidence. Device variants are accepted only after receipt verification.
#[derive(Clone, Copy, Debug)]
pub enum SendEvidence {
    /// Successful PUT or Status committed, covering either body or original tombstone.
    StoreCommitted {
        /// Exact ticket-named store.
        store: StoreId,
        /// Corrected observation time.
        observed_at_ms: u64,
    },
    /// Status gone removes current placement evidence but never historical Sent.
    StoreGone {
        /// Exact ticket-named store.
        store: StoreId,
        /// Corrected observation time.
        observed_at_ms: u64,
    },
    /// Lost response; no positive or negative custody claim.
    Uncertain {
        /// Attempted destination.
        store: StoreId,
        /// Persisted bounded retry deadline.
        retry_at_ms: u64,
    },
    /// Enabled authenticated recipient persistence/read evidence for this exact logical revision.
    Device {
        /// Receipt issuing recipient account.
        peer: AccountId,
        /// Certified device.
        device: DeviceId,
        /// Certified generation.
        generation: u32,
        /// True only for an explicit authenticated Read entry.
        read: bool,
    },
}
/// Folds a verified observation without I/O; store callers commit the result atomically.
pub fn reduce_evidence(
    old: &ClientSendRow,
    evidence: SendEvidence,
) -> MailboxResult<ClientSendRow> {
    let mut row = old.clone();
    if let SendEvidence::Device {
        peer,
        device,
        generation,
        read,
    } = evidence
    {
        if peer != row.peer || row.kind != InnerKind::PACKET || generation == 0 {
            return Err(MailboxError::InvalidInput("receipt scope mismatch"));
        }
        if !row.receipts_allowed {
            return Ok(row);
        }
        for (index, target) in row.targets.as_slice().iter().enumerate() {
            let t = target.decode()?;
            if t.device == device && t.generation == generation {
                row.confirmed_targets |= 1_u32
                    .checked_shl(
                        u32::try_from(index)
                            .map_err(|_| MailboxError::Integrity("target index"))?,
                    )
                    .ok_or(MailboxError::Integrity("target index"))?;
            }
        }
        row.progress = if read || row.progress == DeliveryProgress::READ {
            DeliveryProgress::READ
        } else {
            DeliveryProgress::DELIVERED
        };
        row.hard_complete = true;
        let stopped = terminal(&row);
        if !stopped && row.phase != SendPhase::CANCEL_PENDING {
            row.phase = SendPhase::HARD_COMPLETE;
        }
        if row.phase == SendPhase::EXPIRED {
            row.phase = SendPhase::PROTECTION_INCOMPLETE;
        }
        let mask = if row.targets.len() == 32 {
            u32::MAX
        } else {
            (1_u32 << row.targets.len()) - 1
        };
        let all = !row.targets.is_empty() && row.confirmed_targets == mask;
        let primary_committed = row
            .destinations
            .as_slice()
            .first()
            .map(|d| d.decode().and_then(|d| d.has_custody()))
            .transpose()?
            .unwrap_or(false);
        row.soft_pending =
            if stopped || row.phase == SendPhase::CANCEL_PENDING || all || primary_committed {
                0
            } else {
                1
            };
        schedule(&mut row)?;
        return Ok(row);
    }
    let store = match evidence {
        SendEvidence::StoreCommitted { store, .. }
        | SendEvidence::StoreGone { store, .. }
        | SendEvidence::Uncertain { store, .. } => store,
        SendEvidence::Device { .. } => {
            return Err(MailboxError::Integrity("unreachable device evidence"));
        }
    };
    let mut found = false;
    let mut destinations = Vec::new();
    for (index, bytes) in row.destinations.as_slice().iter().enumerate() {
        let mut d = bytes.decode()?;
        if d.ticket.decode()?.store_id == store {
            found = true;
            match evidence {
                SendEvidence::StoreCommitted { observed_at_ms, .. } => {
                    d.committed = true;
                    d.ever_committed = true;
                    d.uncertain = false;
                    d.last_status_at_ms = observed_at_ms;
                    d.retry_at_ms = observed_at_ms;
                    row.soft_pending &= !(1_u8 << index);
                    if row.progress == DeliveryProgress::SENDING {
                        row.progress = DeliveryProgress::SENT;
                    }
                }
                SendEvidence::StoreGone { observed_at_ms, .. } => {
                    d.committed = false;
                    d.uncertain = false;
                    d.last_status_at_ms = observed_at_ms;
                    d.retry_at_ms = observed_at_ms;
                }
                SendEvidence::Uncertain { retry_at_ms, .. } => {
                    d.uncertain = true;
                    d.retry_at_ms = retry_at_ms;
                }
                SendEvidence::Device { .. } => {}
            }
        }
        destinations.push(CanonicalBytes::from_value(&d)?);
    }
    if !found {
        return Err(MailboxError::InvalidInput("store not named by intent"));
    }
    row.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("destination count"))?;
    finish_evidence(&mut row)?;
    Ok(row)
}

pub(super) fn finish_evidence(row: &mut ClientSendRow) -> MailboxResult<()> {
    if row.phase == SendPhase::PENDING && !row.hard_complete {
        row.phase = SendPhase::HARD_PENDING;
    }
    let all = row
        .destinations
        .as_slice()
        .iter()
        .map(|d| d.decode().and_then(|d| d.has_custody()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .all(|v| v);
    if all && !row.destinations.is_empty() {
        row.hard_complete = true;
        if !terminal(row) && row.phase != SendPhase::CANCEL_PENDING {
            row.phase = SendPhase::HARD_COMPLETE;
        }
    }
    if row.phase == SendPhase::CANCEL_PENDING
        && row.destinations.as_slice().iter().all(|d| {
            d.decode()
                .and_then(|d| d.has_uncertainty())
                .is_ok_and(|uncertain| !uncertain)
        })
    {
        row.phase = SendPhase::CANCELED;
        row.soft_pending = 0;
    }
    if row.phase == SendPhase::EXPIRED && row.progress != DeliveryProgress::SENDING {
        row.phase = SendPhase::PROTECTION_INCOMPLETE;
    }
    schedule(row)
}

fn terminal(row: &ClientSendRow) -> bool {
    matches!(
        row.phase,
        SendPhase::CANCELED
            | SendPhase::EXPIRED
            | SendPhase::PROTECTION_INCOMPLETE
            | SendPhase::FEATURE_UNAVAILABLE
            | SendPhase::INTEGRITY_BLOCKED
    )
}

fn schedule(row: &mut ClientSendRow) -> MailboxResult<()> {
    row.due_at_ms = next_send_due(row)?;
    Ok(())
}

/// Earliest remaining named-store action; completion and unavailable destinations cannot hot retry.
pub fn next_send_due(row: &ClientSendRow) -> MailboxResult<u64> {
    let mut due = u64::MAX;
    for (index, bytes) in row.destinations.as_slice().iter().enumerate() {
        let destination = bytes.decode()?;
        let soft = row.soft_pending & (1_u8 << index) != 0;
        if destination.unavailable {
            continue;
        }
        let prior = destination
            .prior
            .as_slice()
            .iter()
            .map(|p| p.decode())
            .collect::<Result<Vec<_>, _>>()?;
        let pending = prior
            .iter()
            .filter(|p| p.uncertain)
            .map(|p| p.retry_at_ms)
            .min();
        if let Some(pending) = pending {
            due = due.min(pending);
            continue;
        }
        if row.hard_complete && !soft && !destination.uncertain
            || row.phase == SendPhase::CANCEL_PENDING && !destination.uncertain
        {
            continue;
        }
        if !destination.uncertain
            && let Some(retained) = prior
                .iter()
                .filter(|p| p.committed)
                .map(|p| {
                    p.retry_at_ms
                        .max(p.last_status_at_ms.saturating_add(STATUS_RECHECK_MS))
                })
                .min()
        {
            due = due.min(retained);
            continue;
        }
        let next = if destination.committed && !destination.uncertain {
            destination.retry_at_ms.max(
                destination
                    .last_status_at_ms
                    .saturating_add(STATUS_RECHECK_MS),
            )
        } else {
            destination.retry_at_ms
        };
        due = due.min(next);
    }
    Ok(if row.destinations.is_empty() {
        row.due_at_ms
    } else {
        due
    })
}
pub(crate) fn apply_send_evidence_in_write(
    tx: &WriteTransaction,
    key: SendKey,
    evidence: SendEvidence,
) -> MailboxResult<ClientSendRow> {
    let old = persistence::load(tx, key)?;
    let next = reduce_evidence(&old, evidence)?;
    transition_send_in_write(tx, key, old.generation, &next)
}
