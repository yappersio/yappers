//! Scoped store refusal handling; no refusal is translated into a social block.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::error::{ErrorCode, ErrorReply},
};
/// Work outside the frozen transmission, scoped to its actual authority owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconcile {
    /// Refresh authenticated ticket/current peer state.
    Ticket,
    /// Owner can replay its own signed control; contact writers only wait.
    OwnerControl,
    /// Wait/notify authenticated contact control; never replay another account's roster.
    ContactControl,
    /// Obtain a fresh authenticated time sample without renewing a frozen copy.
    Clock,
    /// Refresh the actual credential, never downgrade to anonymous.
    Credential,
    /// Retain evidence and mark this store degraded.
    StoreIntegrity,
    /// This feature requires supported protocol semantics.
    Feature,
    /// Ordinary contact PUT must never start a work solver.
    UnexpectedWork,
}
/// Durable reducer state and optional scoped reconciliation action.
pub struct StoreRefusal {
    /// Updated compact state; freeze fields remain unchanged.
    pub row: ClientSendRow,
    /// Additional authorized control work, outside direct PUT retries.
    pub reconcile: Option<Reconcile>,
}
/// Applies a validated ErrorReply and bounded caller-selected backoff/jitter.
pub fn refuse(
    row: &ClientSendRow,
    store: StoreId,
    error: &ErrorReply,
    now_ms: u64,
    backoff_ms: u64,
) -> MailboxResult<StoreRefusal> {
    let mut next = row.clone();
    let mut found = false;
    let mut destinations = Vec::new();
    let mut other_committed = false;
    for bytes in row.destinations.as_slice() {
        let destination = bytes.decode()?;
        if destination.ticket.decode()?.store_id != store {
            other_committed |= destination.has_custody()?;
        }
    }
    let retry = now_ms.saturating_add(
        backoff_ms
            .clamp(1000, 3_600_000)
            .max(u64::from(error.retry_after_ms).min(3_600_000)),
    );
    for bytes in row.destinations.as_slice() {
        let mut d = bytes.decode()?;
        if d.ticket.decode()?.store_id == store {
            found = true;
            d.retry_at_ms = retry;
            // A refusal is not a Status Gone result. An earlier lost PUT may
            // still have committed, so its exact-copy uncertainty stays open.
            if matches!(
                error.code,
                // An integrity failure is tried again after its backoff: a store answers it
                // for one failed disk write too, and is well again seconds later.
                ErrorCode::UNSUPPORTED | ErrorCode::UPDATE_REQUIRED | ErrorCode::WORK_REQUIRED
            ) || !error.code.is_known()
                || error.code == ErrorCode::MALFORMED && other_committed
            {
                d.unavailable = true;
                if matches!(
                    error.code,
                    ErrorCode::UNSUPPORTED | ErrorCode::UPDATE_REQUIRED
                ) || !error.code.is_known()
                {
                    d.ext.unavailable_format = Some(hub_core::FORMAT_LEVEL);
                } else {
                    d.ext.unavailable_format = None;
                }
            }
        }
        destinations.push(CanonicalBytes::from_value(&d)?);
    }
    if !found {
        return Err(MailboxError::InvalidInput("refusal from unnamed store"));
    }
    next.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("destination count"))?;
    next.due_at_ms = retry;
    let owner = row.kind == InnerKind::OWN_HISTORY;
    let reconcile = match error.code {
        ErrorCode::ADMISSION_DENIED
        | ErrorCode::ALLOCATION_CLOSED
        | ErrorCode::STALE_CONTROL
        | ErrorCode::CONFLICT
        | ErrorCode::NOT_FOUND => Some(if owner {
            Reconcile::OwnerControl
        } else {
            Reconcile::Ticket
        }),
        ErrorCode::CONTROL_REBUILD_REQUIRED => Some(if owner {
            Reconcile::OwnerControl
        } else {
            Reconcile::ContactControl
        }),
        ErrorCode::AUTH_FAILED => Some(Reconcile::Credential),
        ErrorCode::INTEGRITY_FAILURE => Some(Reconcile::StoreIntegrity),
        ErrorCode::WORK_REQUIRED => Some(Reconcile::UnexpectedWork),
        ErrorCode::UNSUPPORTED | ErrorCode::UPDATE_REQUIRED => Some(Reconcile::Feature),
        ErrorCode::EXPIRED => {
            if next.not_after.is_some_and(|deadline| now_ms >= deadline) {
                next.soft_pending = 0;
                next.phase = if next.progress == DeliveryProgress::SENDING {
                    SendPhase::EXPIRED
                } else {
                    SendPhase::PROTECTION_INCOMPLETE
                };
                None
            } else {
                Some(Reconcile::Clock)
            }
        }
        ErrorCode::MALFORMED => {
            if !other_committed {
                next.phase = SendPhase::INTEGRITY_BLOCKED;
                next.soft_pending = 0;
            }
            Some(Reconcile::StoreIntegrity)
        }
        code if !code.is_known() => Some(Reconcile::Feature),
        _ => None,
    };
    if next.phase == SendPhase::PENDING && !next.hard_complete {
        next.phase = SendPhase::HARD_PENDING;
    }
    if next
        .destinations
        .as_slice()
        .iter()
        .all(|d| d.decode().is_ok_and(|d| d.unavailable))
        && !terminal(&next)
    {
        next.phase = SendPhase::FEATURE_UNAVAILABLE;
    }
    next.due_at_ms = hub_store::mailbox::send_intent::next_send_due(&next)?;
    Ok(StoreRefusal {
        row: next,
        reconcile,
    })
}

/// Applies refusal/backoff to the exact old Status identity without resolving
/// its lost result or changing an unrelated current in-flight attempt.
pub fn refuse_variant(
    row: &ClientSendRow,
    store: StoreId,
    copy: CopyId,
    error: &ErrorReply,
    now_ms: u64,
    backoff_ms: u64,
) -> MailboxResult<StoreRefusal> {
    let mut refusal = refuse(row, store, error, now_ms, backoff_ms)?;
    let mut found = false;
    let mut destinations = Vec::new();
    for (before, after) in row
        .destinations
        .as_slice()
        .iter()
        .zip(refusal.row.destinations.as_slice())
    {
        let before = before.decode()?;
        let mut after = after.decode()?;
        if before.ticket.decode()?.store_id == store {
            let retry = after.retry_at_ms;
            after.retry_at_ms = before.retry_at_ms;
            after.uncertain = before.uncertain;
            let mut prior = Vec::new();
            for value in before.prior.as_slice() {
                let mut value = value.decode()?;
                if value.header.decode()?.copy_id == copy {
                    found = true;
                    value.retry_at_ms = retry;
                }
                prior.push(CanonicalBytes::from_value(&value)?);
            }
            after.prior = BoundedVec::new(prior)
                .map_err(|_| MailboxError::Integrity("prior variant count"))?;
        }
        destinations.push(CanonicalBytes::from_value(&after)?);
    }
    if !found {
        return Err(MailboxError::InvalidInput(
            "refusal for unrecorded prior copy",
        ));
    }
    refusal.row.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::Integrity("destination count"))?;
    refusal.row.due_at_ms = hub_store::mailbox::send_intent::next_send_due(&refusal.row)?;
    Ok(refusal)
}

/// Routes a late network refusal by the exact attempted copy identity, preserving
/// independent old-variant retry timing and any newer in-flight transmission.
pub fn refuse_copy(
    row: &ClientSendRow,
    store: StoreId,
    copy: CopyId,
    error: &ErrorReply,
    now_ms: u64,
    backoff_ms: u64,
) -> MailboxResult<StoreRefusal> {
    for bytes in row.destinations.as_slice() {
        let destination = bytes.decode()?;
        if destination.ticket.decode()?.store_id != store {
            continue;
        }
        if destination.prior.as_slice().iter().any(|prior| {
            prior.decode().is_ok_and(|prior| {
                prior
                    .header
                    .decode()
                    .is_ok_and(|header| header.copy_id == copy)
            })
        }) {
            return refuse_variant(row, store, copy, error, now_ms, backoff_ms);
        }
        if destination
            .header
            .as_ref()
            .is_some_and(|header| header.decode().is_ok_and(|header| header.copy_id == copy))
        {
            return refuse(row, store, error, now_ms, backoff_ms);
        }
    }
    Err(MailboxError::InvalidInput("refusal for unrecorded copy"))
}
