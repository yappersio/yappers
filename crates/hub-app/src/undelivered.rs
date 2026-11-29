//! Never-brick R4 (owner decision 2026-11-29): undeliverable messages never fill the outbox.
//!
//! - A delivery still pending [`hub_store::UNDELIVERED_AFTER_MS`] (30 days) after it was queued
//!   is given up as "not delivered" (`DeadLetter`): it leaves the queue, frees its share of the
//!   pending quota, and the conversation shows it failed with "Send again". The delivery retry
//!   runtime's idle sweep walks each account's pending rows one bounded page at a time
//!   ([`UndeliveredSweep`]), so the cost is linear in pending work and spread over time.
//! - When a friendship ends, its pending messages are cancelled at once
//!   ([`cancel_pending_messages`]); its friend controls stay so the peer learns of the end.

use std::collections::BTreeMap;
use std::time::Duration;

use hub_core::ids::AccountId;
use hub_store::{MAX_GIVE_UP_PAGE, PendingRouteCursor, UNDELIVERED_AFTER_MS};
use tokio::time::Instant;

use crate::HubApp;

/// The rest between two full passes over an account's pending deliveries.
const PASS_REST: Duration = Duration::from_secs(60 * 60);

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
    /// Gives up one page of `local`'s deliveries queued more than the undelivered window before
    /// `now_ms`, unless its last full pass ended less than [`PASS_REST`] ago. Answers how many
    /// it gave up.
    pub(crate) fn step(
        &mut self,
        app: &HubApp,
        local: AccountId,
        now_ms: u64,
        now: Instant,
    ) -> usize {
        let place = self.places.entry(local).or_default();
        if place.rest_until.is_some_and(|until| now < until) {
            return 0;
        }
        let Some(queued_before_ms) = now_ms.checked_sub(UNDELIVERED_AFTER_MS) else {
            place.rest_until = Some(now + PASS_REST);
            return 0;
        };
        match app.store().outbox().give_up_undelivered(
            local,
            queued_before_ms,
            now_ms,
            place.cursor,
            MAX_GIVE_UP_PAGE,
        ) {
            Ok(page) => {
                place.cursor = page.next_cursor;
                place.rest_until = place.cursor.is_none().then_some(now + PASS_REST);
                for (_, delivery_id) in &page.given_up {
                    app.dm_delivery_settled(*delivery_id);
                }
                if !page.given_up.is_empty() {
                    tracing::info!(
                        count = page.given_up.len(),
                        "delivery: messages pending past the undelivered window were given up"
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
                for (_, delivery_id) in &page.given_up {
                    app.dm_delivery_settled(*delivery_id);
                }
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
