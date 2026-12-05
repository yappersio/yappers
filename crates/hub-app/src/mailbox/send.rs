//! Option B decisions over durable evidence; this module performs no networking or writes.
pub use hub_core::mailbox::storage_types::client_send::DeliveryProgress;
use hub_core::mailbox::{
    copy::InnerKind,
    ids::{CopyId, StoreId},
    storage_types::client_send::{ClientSendRow, SendPhase},
};
use hub_store::mailbox::{MailboxError, MailboxResult};
/// Cancellation-safe exact contact attempts and durable result application.
pub mod attempt;
/// Current configured service connections for exact contact capabilities.
pub mod connection;
mod controls;
pub(crate) mod epochs;
mod errors;
mod freshness;
/// Full immutable packet materialization using current cached publication evidence.
pub mod materialize;
mod pacing;
mod ticket_wait;
/// Exact session-bound ordinary contact PUT/Status transport, without anonymous fallback.
pub mod transport;
pub use errors::{Reconcile, StoreRefusal, refuse, refuse_copy, refuse_variant};
pub use freshness::{StoreFreshness, observe_store_freshness};
pub use pacing::OwnHistoryPacer;
pub use ticket_wait::{
    MAX_TICKET_REFRESH_BACKOFF_MS, MIN_TICKET_REFRESH_BACKOFF_MS, ticket_refresh_failed,
};
/// Existing live-delivery hedge, measured from starting the live attempt.
pub const LIVE_HEDGE_MS: u64 = 2500;
/// Initial own-history live grace; retries preserve original artifact and timestamp.
pub const OWN_HISTORY_GRACE_MS: u64 = 5000;
/// Committed copies are rechecked only while hard work is open.
pub use hub_store::mailbox::send_intent::STATUS_RECHECK_MS;

/// Hard transport obligation is separate from visible delivery progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hard {
    /// Current ticket/peer authority has not been installed.
    WaitingForTicket,
    /// Bits name still-required primary/secondary custody.
    Pending(u8),
    /// Permitted recipient persistence or every named store committed.
    Complete,
    /// Deadline/cancellation/codec state ended this transport attempt.
    Terminal,
}
/// Optional protection work; never displayed as renewed Sending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftWork {
    /// Primary bit zero and optional secondary bit one.
    pub stores: u8,
}
/// Current opportunity facts, supplied after authority checks by the coordinator.
#[derive(Clone, Copy, Debug)]
pub struct SendOpportunity {
    /// Corrected current milliseconds.
    pub now_ms: u64,
    /// A current recipient connection already exists.
    pub live_link: bool,
    /// Start of this live attempt; absence means it has not started.
    pub live_started_at_ms: Option<u64>,
    /// Primary/secondary snapshots durably published through the required horizon.
    pub authority_ready: u8,
}
/// At most one bounded action per named store, plus a live attempt or preparation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendWork {
    /// Obtain authenticated current peer manifest/ticket state; no anonymous downgrade.
    RefreshTicket,
    /// Start the existing live p2p delivery path without blocking the mailbox hedge.
    Live,
    /// Publish the exact pinned authority material before this store's first PUT.
    PublishAuthority(StoreId),
    /// Freeze the complete Inner/header/seed in a durable transaction before sending.
    Materialize,
    /// Send the exact persisted copy to a named store.
    Put(StoreId),
    /// Resolve a lost reply or periodic hard-work custody recheck.
    Status(StoreId),
    /// Resolve or recheck an exact earlier authorized outer identity before a replacement PUT.
    StatusVariant {
        /// Originally named destination.
        store: StoreId,
        /// Exact retained prior identity; the reply cannot be applied to a newer variant.
        copy_id: CopyId,
    },
    /// No work is ready before this corrected time.
    WaitUntil(u64),
}
/// Shared live-start and hedge decisions consumed by both the direct owner and the send reducer.
pub(crate) fn live_actions(opportunity: SendOpportunity) -> Vec<SendWork> {
    let mut actions = Vec::new();
    if opportunity.live_started_at_ms.is_none() {
        actions.push(SendWork::Live);
    }
    let hedge = opportunity
        .live_link
        .then_some(opportunity.live_started_at_ms)
        .flatten()
        .and_then(|at| at.checked_add(LIVE_HEDGE_MS));
    if opportunity.live_link && opportunity.live_started_at_ms.is_none()
        || hedge.is_some_and(|until| opportunity.now_ms < until)
    {
        actions.push(SendWork::WaitUntil(
            hedge.unwrap_or(opportunity.now_ms.saturating_add(LIVE_HEDGE_MS)),
        ));
    }
    actions
}

/// Computes outstanding hard/soft work without interpreting a storage ACK as delivery.
pub fn work_state(row: &ClientSendRow) -> MailboxResult<(Hard, SoftWork)> {
    let hard = if terminal(row) {
        Hard::Terminal
    } else if row.hard_complete {
        Hard::Complete
    } else if row.destinations.is_empty() {
        Hard::WaitingForTicket
    } else {
        let mut mask = 0;
        for (index, d) in row.destinations.as_slice().iter().enumerate() {
            if !d.decode()?.has_custody()? {
                mask |= 1_u8 << index;
            }
        }
        Hard::Pending(mask)
    };
    Ok((
        hard,
        SoftWork {
            stores: row.soft_pending,
        },
    ))
}
/// Chooses only named destinations; a receipt winning a race never adds another one.
pub fn next_work(
    row: &ClientSendRow,
    opportunity: SendOpportunity,
) -> MailboxResult<Vec<SendWork>> {
    if terminal(row) || opportunity.now_ms >= hub_store::mailbox::send_intent::send_deadline(row) {
        return Ok(Vec::new());
    }
    if row.destinations.is_empty() {
        if row.hard_complete && row.soft_pending == 0 {
            return Ok(Vec::new());
        }
        return Ok(vec![if opportunity.now_ms < row.due_at_ms {
            SendWork::WaitUntil(row.due_at_ms)
        } else {
            SendWork::RefreshTicket
        }]);
    }
    let own = row.kind == InnerKind::OWN_HISTORY;
    let packet = row.kind == InnerKind::PACKET;
    let cancel_pending = row.phase == SendPhase::CANCEL_PENDING;
    let mut actions = if packet && !cancel_pending && !row.hard_complete {
        live_actions(opportunity)
    } else {
        Vec::new()
    };
    if actions
        .iter()
        .any(|action| matches!(action, SendWork::WaitUntil(_)))
    {
        return Ok(actions);
    }
    if own
        && let Some(until) = row.created_at_ms.checked_add(OWN_HISTORY_GRACE_MS)
        && opportunity.now_ms < until
    {
        actions.push(SendWork::WaitUntil(until));
        return Ok(actions);
    }
    let mut next = u64::MAX;
    let mut materialize = false;
    for (index, bytes) in row.destinations.as_slice().iter().enumerate() {
        let d = bytes.decode()?;
        let store = d.ticket.decode()?.store_id;
        let soft = row.soft_pending & (1_u8 << index) != 0;
        let cancel = row.phase == SendPhase::CANCEL_PENDING;
        if d.unavailable {
            continue;
        }
        let prior = d
            .prior
            .as_slice()
            .iter()
            .map(|p| p.decode())
            .collect::<Result<Vec<_>, _>>()?;
        let uncertain = prior.iter().any(|p| p.uncertain);
        let retained = prior.iter().any(|p| p.committed);
        if uncertain || retained && !d.uncertain && (!row.hard_complete || soft) && !cancel {
            for variant in &prior {
                if !variant.uncertain && (!variant.committed || uncertain) {
                    continue;
                }
                let due = if variant.uncertain {
                    variant.retry_at_ms
                } else {
                    variant
                        .retry_at_ms
                        .max(variant.last_status_at_ms.saturating_add(STATUS_RECHECK_MS))
                };
                if opportunity.now_ms >= due {
                    actions.push(SendWork::StatusVariant {
                        store,
                        copy_id: variant.header.decode()?.copy_id,
                    });
                } else {
                    next = next.min(due);
                }
            }
            // An unresolved old ID may already be retained. It wins before a
            // replacement can add another ID, even after a fresh signed ticket.
            continue;
        }
        if row.hard_complete && !soft && !d.uncertain && !cancel {
            continue;
        }
        if cancel && !d.uncertain {
            continue;
        }
        let status_due = d.last_status_at_ms.saturating_add(STATUS_RECHECK_MS);
        let due = if d.committed && !d.uncertain {
            status_due.max(d.retry_at_ms)
        } else {
            d.retry_at_ms
        };
        if opportunity.now_ms < due {
            next = next.min(due);
            continue;
        }
        if d.uncertain || d.committed {
            actions.push(SendWork::Status(store));
            continue;
        }
        if cancel {
            continue;
        }
        if opportunity.authority_ready & (1_u8 << index) == 0 {
            actions.push(SendWork::PublishAuthority(store));
            continue;
        }
        if row.inner_hash.is_none() {
            materialize = true;
        } else {
            actions.push(SendWork::Put(store));
        }
    }
    if materialize {
        actions.push(SendWork::Materialize);
    }
    if actions.is_empty() && next != u64::MAX {
        actions.push(SendWork::WaitUntil(next));
    }
    Ok(actions)
}
/// Ends timed-out protection without regressing Sent/Delivered/Read.
pub fn expire(row: &ClientSendRow, now_ms: u64) -> MailboxResult<ClientSendRow> {
    let mut next = row.clone();
    if row.phase == SendPhase::CANCELED {
        return Ok(next);
    }
    let deadline = hub_store::mailbox::send_intent::send_deadline(row);
    if now_ms < deadline {
        return Err(MailboxError::InvalidInput("send deadline not reached"));
    }
    next.soft_pending = 0;
    next.phase = if row.phase == SendPhase::CANCEL_PENDING {
        SendPhase::CANCELED
    } else if row.progress == DeliveryProgress::SENDING {
        SendPhase::EXPIRED
    } else {
        SendPhase::PROTECTION_INCOMPLETE
    };
    Ok(next)
}
/// Stops new transmissions; uncertain in-flight work can still be resolved by Status.
pub fn cancel(row: &ClientSendRow) -> MailboxResult<ClientSendRow> {
    let mut next = row.clone();
    next.soft_pending = 0;
    let finished = matches!(
        row.phase,
        SendPhase::CANCELED | SendPhase::EXPIRED | SendPhase::PROTECTION_INCOMPLETE
    );
    next.phase = if !finished
        && row
            .destinations
            .as_slice()
            .iter()
            .any(|d| d.decode().and_then(|d| d.has_uncertainty()).unwrap_or(true))
    {
        SendPhase::CANCEL_PENDING
    } else {
        SendPhase::CANCELED
    };
    Ok(next)
}
/// Ends the optional protection of a message that already reached its recipient, as
/// [`expire`] does at the deadline, once its mailbox copy kept failing
/// ([`attempt::backoff::SOFT_PROTECTION_GIVE_UP_MS`]); `None` for any other row, whose
/// work runs to its own deadline.
pub(crate) fn give_up_protection(row: &ClientSendRow) -> Option<ClientSendRow> {
    if !row.hard_complete
        || row.progress == DeliveryProgress::SENDING
        || terminal(row)
        || row.phase == SendPhase::CANCEL_PENDING
    {
        return None;
    }
    let mut next = row.clone();
    next.soft_pending = 0;
    next.phase = SendPhase::PROTECTION_INCOMPLETE;
    Some(next)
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
#[cfg(test)]
mod error_tests;
#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
mod variant_tests;
