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
//! - The age is never read from one wall-clock reading alone, so a clock jumped forward gives
//!   up nothing ([`SweepClock`]).
//! - When a friendship ends, its pending messages are cancelled at once
//!   ([`cancel_pending_messages`]); its friend controls stay so the peer learns of the end.

use std::collections::BTreeMap;
use std::time::Duration;

use hub_core::ids::{AccountId, DeliveryId};
use hub_store::{
    GiveUpCutoffs, MAX_GIVE_UP_PAGE, PendingRouteCursor, UNDELIVERED_AFTER_MS,
    UNDELIVERED_CONTROL_AFTER_MS,
};
use tokio::time::Instant;

use crate::{HubApp, StateInvalidationScope};

/// The rest between two full passes over an account's pending deliveries.
const PASS_REST: Duration = Duration::from_secs(60 * 60);

/// The time a give-up compares queue times against, robust against a clock jump.
///
/// With our servers' agreed offset ([`crate::message_clock::MessageClock`]) it is the agreed
/// time: a local clock moved forward is corrected back. Without one, it is the wall time when
/// this sweep first ran plus the monotonic time since, and a kind's window applies only once
/// that much monotonic time has really passed: every delivery that existed at the anchor is
/// then at least that old, however wrong the wall clock was at the anchor, and one jumped
/// after it moves nothing.
#[derive(Default)]
struct SweepClock {
    anchor: Option<(u64, Instant)>,
}

impl SweepClock {
    fn cutoffs(
        &mut self,
        agreed_now_ms: Option<u64>,
        raw_now_ms: u64,
        now: Instant,
    ) -> GiveUpCutoffs {
        let window = |now_ms: u64, after: u64| now_ms.checked_sub(after);
        if let Some(agreed) = agreed_now_ms {
            return GiveUpCutoffs {
                messages_before_ms: window(agreed, UNDELIVERED_AFTER_MS),
                controls_before_ms: window(agreed, UNDELIVERED_CONTROL_AFTER_MS),
            };
        }
        let (anchor_ms, anchor_at) = *self.anchor.get_or_insert((raw_now_ms, now));
        let elapsed =
            u64::try_from(now.saturating_duration_since(anchor_at).as_millis()).unwrap_or(u64::MAX);
        let anchored = anchor_ms.saturating_add(elapsed);
        let proven = |after: u64| {
            (elapsed >= after)
                .then(|| window(anchored, after))
                .flatten()
        };
        GiveUpCutoffs {
            messages_before_ms: proven(UNDELIVERED_AFTER_MS),
            controls_before_ms: proven(UNDELIVERED_CONTROL_AFTER_MS),
        }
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
    clock: SweepClock,
}

impl UndeliveredSweep {
    /// Gives up one page of `local`'s deliveries past their kind's window at `raw_now_ms` (the
    /// local clock), unless its last full pass ended less than [`PASS_REST`] ago. Answers how
    /// many it gave up.
    pub(crate) fn step(
        &mut self,
        app: &HubApp,
        local: AccountId,
        raw_now_ms: u64,
        now: Instant,
    ) -> usize {
        let agreed = app
            .message_clock()
            .offset_ms(raw_now_ms)
            .map(|offset| hub_core::message_clock::corrected(raw_now_ms, offset));
        let cutoffs = self.clock.cutoffs(agreed, raw_now_ms, now);
        let place = self.places.entry(local).or_default();
        if place.rest_until.is_some_and(|until| now < until) {
            return 0;
        }
        if cutoffs == GiveUpCutoffs::default() {
            place.rest_until = Some(now + PASS_REST);
            return 0;
        }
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

    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

    /// Never-brick R4: without an agreed time, a wall clock jumped a year forward gives up
    /// nothing until that much time has really passed.
    #[tokio::test(start_paused = true)]
    async fn a_forward_clock_jump_gives_up_nothing_without_real_time() {
        let mut clock = SweepClock::default();
        let start = 1_800_000_000_000;
        let now = Instant::now();
        assert_eq!(clock.cutoffs(None, start, now), GiveUpCutoffs::default());
        // The wall clock jumps a year ahead a minute later: still nothing.
        let jumped = start + 400 * DAY_MS;
        let later = now + Duration::from_secs(60);
        assert_eq!(clock.cutoffs(None, jumped, later), GiveUpCutoffs::default());
        // Thirty real days on: messages from before the anchor are due, controls not yet.
        let month = now + Duration::from_millis(UNDELIVERED_AFTER_MS);
        let cutoffs = clock.cutoffs(None, jumped + 30 * DAY_MS, month);
        assert_eq!(cutoffs.messages_before_ms, Some(start));
        assert_eq!(cutoffs.controls_before_ms, None);
        // A year of real time: controls too.
        let year = now + Duration::from_millis(UNDELIVERED_CONTROL_AFTER_MS);
        let cutoffs = clock.cutoffs(None, jumped, year);
        assert_eq!(
            cutoffs.controls_before_ms,
            Some(start),
            "anchored on the first reading, not the jumped one"
        );
    }

    /// Never-brick R4: with our servers' agreed time, the windows read from it, not from the
    /// local clock.
    #[test]
    fn the_agreed_time_sets_the_windows() {
        let mut clock = SweepClock::default();
        let agreed = 1_800_000_000_000;
        let cutoffs = clock.cutoffs(Some(agreed), agreed + 400 * DAY_MS, Instant::now());
        assert_eq!(
            cutoffs.messages_before_ms,
            Some(agreed - UNDELIVERED_AFTER_MS)
        );
        assert_eq!(
            cutoffs.controls_before_ms,
            Some(agreed - UNDELIVERED_CONTROL_AFTER_MS)
        );
    }
}
