//! Never-brick R4 (owner decision 2026-11-29): undeliverable work never fills the outbox.
//!
//! - A message still pending [`hub_store::UNDELIVERED_AFTER_MS`] (30 days) after it was queued,
//!   and a friend control (or any other kind) still pending
//!   [`hub_store::UNDELIVERED_CONTROL_AFTER_MS`] (a year), is given up as "not delivered"
//!   (`DeadLetter`): it leaves the queue and frees its share of the pending quota. A given-up
//!   message shows as not delivered with "Send again" (its text stays in the message archive),
//!   and a receipt that still arrives later turns it into delivered. The delivery retry
//!   runtime's idle sweep walks each account's pending rows one bounded page at a time
//!   ([`UndeliveredSweep`]), so the cost is linear in pending work and spread over time.
//! - The age is measured from the delivery's queue time by the store's queue clock
//!   ([`hub_store::Store::queue_clock`], the shared elapsed counter), never from the message's
//!   own stamp or one wall-clock reading: a clock jumped forward or set back neither gives up
//!   fresh work nor holds old work. Each sweep step moves the clock on; a delivery queued after
//!   its reading (the clock's file was lost and it started over) is queued anew at it.
//! - When a friendship ends, its pending messages are cancelled at once
//!   ([`cancel_pending_messages`]); its friend controls stay so the peer learns of the end.

use std::collections::BTreeMap;
use std::time::Duration;

use hub_core::{
    ids::{AccountId, DeliveryId},
    time::elapsed::Sample,
};
use hub_store::{
    GiveUpCutoffs, MAX_GIVE_UP_PAGE, PendingRouteCursor, UNDELIVERED_AFTER_MS,
    UNDELIVERED_CONTROL_AFTER_MS,
};
use tokio::time::Instant;

use crate::{HubApp, StateInvalidationScope};

/// The rest between two full passes over an account's pending deliveries.
const PASS_REST: Duration = Duration::from_secs(60 * 60);

/// The cutoffs at queue-clock reading `now_ms` ([`hub_store::Store::queue_clock`]): the same
/// clock the queue times were recorded with, jump-bounded and kept across restarts.
fn cutoffs_at(now_ms: u64) -> GiveUpCutoffs {
    GiveUpCutoffs {
        queue_now_ms: now_ms,
        messages_before_ms: now_ms.checked_sub(UNDELIVERED_AFTER_MS),
        controls_before_ms: now_ms.checked_sub(UNDELIVERED_CONTROL_AFTER_MS),
    }
}

/// One account's place in its pass.
#[derive(Default)]
struct Place {
    cursor: Option<PendingRouteCursor>,
    rest_until: Option<Instant>,
}

/// The give-up walk the retry runtime's idle sweep drives: one page per account per sweep.
#[derive(Default)]
pub(crate) struct UndeliveredSweep {
    places: BTreeMap<AccountId, Place>,
}

impl UndeliveredSweep {
    /// Gives up one page of `local`'s deliveries past their kind's window by the store's queue
    /// clock, moved on first, unless its last full pass ended less than [`PASS_REST`] ago
    /// (`now`); `raw_now_ms` stamps the terminal rows. Every pass walks, even before any window
    /// can have passed: it queues anew what a clock that started over left ahead of it. Answers
    /// how many it gave up.
    pub(crate) fn step(
        &mut self,
        app: &HubApp,
        local: AccountId,
        raw_now_ms: u64,
        now: Instant,
    ) -> usize {
        let place = self.places.entry(local).or_default();
        if place.rest_until.is_some_and(|until| now < until) {
            return 0;
        }
        let advance = app.store().queue_clock().advance(Sample::now());
        if let Some(kind) = advance.kept {
            tracing::debug!(?kind, "delivery: the outbox queue clock was not kept");
        }
        let cutoffs = cutoffs_at(advance.total_ms);
        match app.store().outbox().give_up_undelivered(
            local,
            cutoffs,
            raw_now_ms,
            place.cursor,
            MAX_GIVE_UP_PAGE,
        ) {
            Ok(page) => {
                place.cursor = page.next_cursor;
                place.rest_until = place.cursor.is_none().then_some(now + PASS_REST);
                settled(app, local, &page.given_up);
                if !page.given_up.is_empty() {
                    tracing::info!(
                        count = page.given_up.len(),
                        "delivery: work pending past its undelivered window was given up"
                    );
                }
                page.given_up.len()
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "delivery: the undelivered sweep failed; tried again later"
                );
                place.cursor = None;
                place.rest_until = Some(now + PASS_REST);
                0
            }
        }
    }
}

/// Tells the conversations and the activity list that these deliveries ended, so an open chat
/// shows "not delivered" at once.
fn settled(app: &HubApp, local: AccountId, ended: &[(AccountId, DeliveryId)]) {
    if ended.is_empty() {
        return;
    }
    let mut scopes = Vec::with_capacity(ended.len() + 1);
    for (peer, delivery_id) in ended {
        app.dm_delivery_settled(*delivery_id);
        scopes.push(StateInvalidationScope::Delivery {
            peer_account_id: *peer,
            delivery_id: *delivery_id,
        });
    }
    scopes.push(StateInvalidationScope::Activity);
    let _ = app.publish_state_invalidation(local, scopes);
}

/// Cancels every pending message from `local` to `peer`: their friendship ended, so none of it
/// can be delivered. Best effort, page by page; a failure is logged and the 30-day give-up
/// still frees them later.
pub(crate) fn cancel_pending_messages(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    now_ms: u64,
) {
    let mut cursor = None;
    loop {
        match app.store().outbox().cancel_pending_route(
            local,
            peer,
            now_ms,
            cursor,
            MAX_GIVE_UP_PAGE,
        ) {
            Ok(page) => {
                settled(app, local, &page.given_up);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => return,
                }
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "delivery: an ended friendship's messages were not cancelled"
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Messages give up after thirty days and controls after a year of queue-clock time.
    #[test]
    fn the_windows_read_from_the_queue_clock() {
        let now = 1_800_000_000_000;
        let cutoffs = cutoffs_at(now);
        assert_eq!(cutoffs.messages_before_ms, Some(now - UNDELIVERED_AFTER_MS));
        assert_eq!(
            cutoffs.controls_before_ms,
            Some(now - UNDELIVERED_CONTROL_AFTER_MS)
        );
        let young = cutoffs_at(1);
        assert_eq!(
            (young.messages_before_ms, young.controls_before_ms),
            (None, None)
        );
    }
}
