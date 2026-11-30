//! Never-brick R4 (owner decision 2026-11-29): the outbox never fills with work no one will
//! take. A message (generic packet: user content) still pending [`UNDELIVERED_AFTER_MS`] after
//! it was queued becomes `DeadLetter` ("not delivered"): it leaves the queue and frees its share
//! of the pending quota, and the conversation shows it as not delivered so the person can send
//! it again. Friend controls and every other kind wait [`UNDELIVERED_CONTROL_AFTER_MS`] (a
//! friend away for months still learns the decision), so nothing stays queued for ever. The
//! message text itself lives in the message archive, not here: giving up never deletes it. When
//! a friendship ends, its pending messages (generic packets) are cancelled at once; its friend
//! controls (the removal itself) stay queued so the peer still learns of it.
//!
//! Both walk the pending-route index in bounded pages, so the cost is linear in the pending
//! deliveries they look at, never in history.

use super::pending_index::sender_bounds;
use super::*;

/// How long a delivery may stay pending before it is given up as not delivered. Bound class:
/// latest-state queue; time frees it (and so does a receipt or a cancel before then).
pub const UNDELIVERED_AFTER_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// How long a friend control or any other non-message delivery may stay pending before it is
/// given up. Bound class: latest-state queue; time frees it.
pub const UNDELIVERED_CONTROL_AFTER_MS: u64 = 365 * 24 * 60 * 60 * 1_000;

/// The queue times (by the store's queue clock, [`crate::QueueClock`], never the message's own
/// stamp) at or before which deliveries are given up, by kind; `None` gives up none of that kind
/// on this page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GiveUpCutoffs {
    /// Generic packets (messages) queued at or before this.
    pub messages_before_ms: Option<u64>,
    /// Every other kind (friend controls) queued at or before this.
    pub controls_before_ms: Option<u64>,
}

/// The most pending-index rows one give-up page looks at.
pub const MAX_GIVE_UP_PAGE: usize = 256;

/// What one give-up page did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GiveUpPage {
    /// Each delivery given up, with the peer it was for.
    pub given_up: Vec<(AccountId, DeliveryId)>,
    /// Where the next page starts; `None` once the sender's pending rows were all looked at.
    pub next_cursor: Option<PendingRouteCursor>,
}

impl OutboxRepository<'_> {
    /// Gives up `local`'s pending deliveries queued at or before their kind's cutoff as
    /// `DeadLetter`, looking at up to `limit` pending rows from `after` in one durable write.
    pub fn give_up_undelivered(
        &self,
        local: AccountId,
        cutoffs: GiveUpCutoffs,
        now_ms: u64,
        after: Option<PendingRouteCursor>,
        limit: usize,
    ) -> Result<GiveUpPage, OutboxStoreError> {
        if limit == 0 || limit > MAX_GIVE_UP_PAGE {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let (start, end) = sender_bounds(local);
        self.give_up_range(
            start,
            end,
            after,
            limit,
            now_ms,
            OutboxState::DeadLetter,
            |meta, kind| {
                let cutoff = if kind == PacketKind::GENERIC {
                    cutoffs.messages_before_ms
                } else {
                    cutoffs.controls_before_ms
                };
                cutoff.is_some_and(|cutoff| meta.queued_at_ms <= cutoff)
            },
        )
    }

    /// Cancels every pending message (generic packet) from `local` to `peer` (the friendship
    /// ended), up to `limit` rows from `after` in one durable write. Friend controls stay.
    pub fn cancel_pending_route(
        &self,
        local: AccountId,
        peer: AccountId,
        now_ms: u64,
        after: Option<PendingRouteCursor>,
        limit: usize,
    ) -> Result<GiveUpPage, OutboxStoreError> {
        if limit == 0 || limit > MAX_GIVE_UP_PAGE {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let (start, end) = pending_route_bounds(local, peer);
        self.give_up_range(
            start,
            end,
            after,
            limit,
            now_ms,
            OutboxState::Cancelled,
            |_, kind| kind == PacketKind::GENERIC,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn give_up_range(
        &self,
        start: [u8; pending_index::PENDING_INDEX_KEY_BYTES],
        end: [u8; pending_index::PENDING_INDEX_KEY_BYTES],
        after: Option<PendingRouteCursor>,
        limit: usize,
        now_ms: u64,
        target: OutboxState,
        give_up: impl Fn(&DeliveryMeta, PacketKind) -> bool,
    ) -> Result<GiveUpPage, OutboxStoreError> {
        use std::ops::Bound::{Excluded, Included};
        let write = crate::durable_write(&self.store.database())?;
        let mut page = GiveUpPage::default();
        let mut chosen = Vec::new();
        {
            // A cursor from another range cannot escape the requested one.
            let after_key = after
                .map(|cursor| cursor.0)
                .filter(|key| *key >= start && *key <= end);
            let lower = after_key
                .as_ref()
                .map_or(Included(start.as_slice()), |key| Excluded(key.as_slice()));
            let index = write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
            let outbox = write.open_table(schema::OUTBOX)?;
            let revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
            let mut last = None;
            let mut examined = 0;
            for row in index.range::<&[u8]>((lower, Included(end.as_slice())))? {
                if examined == limit {
                    page.next_cursor = last.map(PendingRouteCursor);
                    break;
                }
                examined += 1;
                let (key, _) = row?;
                let key = pending_index::index_key(key.value())?;
                last = Some(key);
                let (_, peer, delivery_id) = decode_pending_index_key(&key)?;
                let Some(value) = outbox.get(delivery_id.as_bytes().as_slice())? else {
                    continue;
                };
                let meta = decode_meta(value.value())?;
                if meta.state != OutboxState::Pending {
                    continue;
                }
                let revision = revisions
                    .get(revision_key(delivery_id, meta.active_revision).as_slice())?
                    .ok_or(OutboxStoreError::Corrupt(
                        "pending outbox revision is missing",
                    ))?;
                let kind = decode_revision(revision.value())?.kind;
                if give_up(&meta, kind) {
                    chosen.push((peer, delivery_id));
                }
            }
        }
        if chosen.is_empty() {
            // Nothing to give up on this page: no durable commit for a read-only look.
            write.abort()?;
            return Ok(page);
        }
        for (peer, delivery_id) in chosen {
            self.transition_terminal_in_write(&write, delivery_id, target, now_ms, false)?;
            page.given_up.push((peer, delivery_id));
        }
        write.commit()?;
        Ok(page)
    }
}
