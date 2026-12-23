//! Space flood #1 (red team 2026-11-24, finding 1): the content index's
//! bound on the channel objects a device keeps.
//!
//! A writer lane may carry many publications, each naming a channel object
//! of up to 32 KiB. Three rules keep what one author stores on every other
//! member's device bounded, at O(1) reads and writes per object:
//!
//! - **Superseded edits are reclaimed.** A message keeps the object of its
//!   create -- whose attachments and reply every revision shows
//!   (`super::super::projection::shown_revision`) -- and of its current
//!   revision, the winning edit by the message row's `(created_at, op)`
//!   order, which every device holding the same edits picks alike. Every
//!   other edit's object is reclaimed: at once when it arrives below the
//!   winner, and when a later edit takes its place. One that wins again is
//!   released and may be stored when it comes again.
//!   A released edit joins the objectless list, so sync fetches its object
//!   again on its own (`super::super::objects`).
//! - **An object that is no message is reclaimed.** The decrypt worker
//!   (`super::super::derived`) opens each revision it derives; one whose
//!   object does not open under its epoch's key, whose plaintext is no
//!   canonical message body within the body's bounds, or whose text is over
//!   [`MESSAGE_TEXT_CHARS`] characters (red team finding 8) is reclaimed and
//!   shows as malformed. A body that decodes is within its declared shape:
//!   the container's length is the plaintext's plus a fixed overhead,
//!   checked when it opens, and the body's decoder refuses every byte past
//!   its bounded fields.
//! - **Two byte rates per author.** Admission charges each object it
//!   stores to `OBJECT_BUDGETS` twice: under (channel, author), at most
//!   [`OBJECT_BUDGET_BYTES`] (32 MiB), and under (Space, author), at most
//!   [`SPACE_OBJECT_BUDGET_BYTES`] (256 MiB), so a flood spread over many
//!   channels stops too. Each is one latest-state row, a level and the time
//!   it was written, that drains over [`OBJECT_BUDGET_WINDOW_MS`] of this
//!   device's clock (never-brick SP-2, decision 2026-11-29: no
//!   lifetime per-member budget): a rate, not a count, so a prolific author
//!   is never silenced for good. Past either, the object is not stored yet:
//!   its publication joins the objectless list, and sync fetches it again on
//!   a later pass, once the level has drained. A rate counts what comes in,
//!   so nothing credits it back: a deletion makes no more intake safe. An
//!   index rebuild resets the levels, never charging the history held. The
//!   rates bound this device's intake only. What shows does not depend on them.
//!
//! [`MESSAGE_TEXT_CHARS`]: hub_core::limits::MESSAGE_TEXT_CHARS
//!
//! An object that does not open is forged or broken for good and never
//! fetched again. One that opens to a plaintext this build does not read --
//! a newer build's format, perhaps -- is reclaimed under this build's
//! [`BODY_RULES_VERSION`] only: the index records the body rules it was
//! built under, so an app with other rules rebuilds it, and that rebuild
//! drops the verdict and fetches the object again.
//!
//! [`BODY_RULES_VERSION`]: hub_core::channel_message_payload::BODY_RULES_VERSION
//!
//! A reclaim is one `OBJECT_RECLAIMS` row; applying the delta that writes
//! it deletes the object in the same write (`hub_store`), and admission
//! stores no object such a row names. The object goes only when no live
//! revision -- every stored create, and a message's current edit -- still
//! names it: `OBJECT_REFERENCES` keeps one count per room and digest, so a
//! superseded edit cannot delete an object a sibling create still shows.

use hub_core::channel_message_payload::BODY_RULES_VERSION;
use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelObjectCommitmentDigest, RoomId, RoomOperationId, RoomScopeId},
};
use hub_store::{object_budgets_key, object_reclaims_key, object_references_key};

use super::*;

/// The most channel-object bytes one author's messages in one channel take
/// on another member's device: 32 MiB, some 100,000 ordinary messages or a
/// thousand of the largest. An honest member never meets it; a flood stops
/// there per channel, whatever its devices.
///
/// bound: stranger -- a byte rate per author that drains over an hour; an object past it is
/// listed without its object and fetched later (SP-2).
pub(in crate::scoped_room) const OBJECT_BUDGET_BYTES: u64 = 32 * 1_024 * 1_024;

/// The most channel-object bytes one author's messages take across a whole
/// Space on another member's device: 256 MiB, eight channels' worth at the
/// channel budget. It stops a flood spread over many channels, which the
/// channel budget alone multiplies.
///
/// bound: stranger -- a byte rate per author that drains over an hour; an object past it is
/// listed without its object and fetched later (SP-2).
pub(in crate::scoped_room) const SPACE_OBJECT_BUDGET_BYTES: u64 = 256 * 1_024 * 1_024;

/// The time a full budget takes to drain: one hour of this device's clock.
/// Class: rate limit against a member's object flood; time frees it.
pub(in crate::scoped_room) const OBJECT_BUDGET_WINDOW_MS: u64 = 60 * 60 * 1_000;

/// The derive-key context of the Space budget's pseudo-topic.
const SPACE_BUDGET_CONTEXT: &str = "hub.room-scoped-space-object-budget.v1";

/// The pseudo-topic the Space-wide budget of `room_id` is kept under, which
/// no channel topic can equal.
fn space_budget_topic(room_id: RoomId) -> RoomScopeId {
    let mut hasher = blake3::Hasher::new_derive_key(SPACE_BUDGET_CONTEXT);
    hasher.update(room_id.as_bytes());
    RoomScopeId::from_bytes(*hasher.finalize().as_bytes())
}

/// One object an author's budgets are charged for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scoped_room) struct ObjectCharge {
    pub(in crate::scoped_room) topic: RoomScopeId,
    pub(in crate::scoped_room) account: AccountId,
    pub(in crate::scoped_room) bytes: u64,
}

#[cfg(test)]
thread_local! {
    /// Test-only: a budget this thread's admissions use in place of
    /// [`OBJECT_BUDGET_BYTES`], so a test reaches it with a few objects.
    pub(in crate::scoped_room) static BUDGET_OVERRIDE: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
    /// Test-only: the clock the budgets drain by; it stands still unless a
    /// test moves it.
    pub(in crate::scoped_room) static BUDGET_CLOCK_MS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// The clock the budgets drain by: this device's wall clock.
fn budget_now_ms() -> u64 {
    #[cfg(test)]
    {
        BUDGET_CLOCK_MS.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }
}

/// The budgets in force, channel and Space: [`OBJECT_BUDGET_BYTES`] and
/// [`SPACE_OBJECT_BUDGET_BYTES`], or a test's own channel budget with a
/// Space budget twice it.
fn budget_limits() -> (u64, u64) {
    #[cfg(test)]
    if let Some(limit) = BUDGET_OVERRIDE.with(std::cell::Cell::get) {
        return (limit, 2 * limit);
    }
    (OBJECT_BUDGET_BYTES, SPACE_OBJECT_BUDGET_BYTES)
}

/// Why an object was reclaimed (`OBJECT_RECLAIMS`' value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scoped_room) enum Reclaim {
    /// An edit that is not its message's current revision.
    Superseded = 1,
    /// Its object did not open under its epoch's key: forged or broken
    /// ciphertext, kept for good.
    Invalid = 2,
    /// A purge or prune covers it (P-MODERATION-SCALE).
    Moderated = 3,
    /// Its object opened to a plaintext this build does not read as a
    /// message body within its bounds: kept while [`BODY_RULES_VERSION`]
    /// stays.
    ///
    /// [`BODY_RULES_VERSION`]: hub_core::channel_message_payload::BODY_RULES_VERSION
    Unreadable = 4,
}

impl Reclaim {
    /// This reason's `OBJECT_RECLAIMS` value: an unreadable verdict carries
    /// the body rules that made it.
    fn value(self) -> Vec<u8> {
        let mut value = vec![self as u8];
        if self == Self::Unreadable {
            value.extend(BODY_RULES_VERSION.to_be_bytes());
        }
        value
    }
}

/// Whether the reclaim row `value` still holds in this build: an unreadable
/// verdict other body rules made does not.
fn reclaim_holds(value: &[u8]) -> bool {
    match value.split_first() {
        Some((&reason, version)) if reason == Reclaim::Unreadable as u8 => {
            version == BODY_RULES_VERSION.to_be_bytes()
        }
        _ => true,
    }
}

/// Whether the reclaim row `value` shows its revision as malformed for good
/// in this build, not pending.
pub(in crate::scoped_room) fn reclaim_malformed(value: &[u8]) -> bool {
    reclaim_holds(value)
        && value.first().is_some_and(|&reason| {
            reason == Reclaim::Invalid as u8 || reason == Reclaim::Unreadable as u8
        })
}

impl IndexBatch<'_> {
    /// The object the stored publication `operation_id`, in the lane
    /// `lane_scope`, names, and its ciphertext's declared length.
    pub(in crate::scoped_room) fn publication_object(
        &self,
        lane_scope: RoomScopeId,
        operation_id: RoomOperationId,
    ) -> Result<Option<(ChannelObjectCommitmentDigest, u64)>, ScopedRoomError> {
        let Some(operation) = self.operation(lane_scope, operation_id)? else {
            return Ok(None);
        };
        let Ok(publication) = decode_scoped_channel_publication(&operation) else {
            return Ok(None);
        };
        let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment) else {
            return Ok(None);
        };
        Ok(Some((
            digest,
            publication.commitment.binding.ciphertext_bytes,
        )))
    }

    /// Whether a reclaim row names `digest`: admission stores no such object.
    pub(in crate::scoped_room) fn object_reclaimed(
        &self,
        digest: ChannelObjectCommitmentDigest,
    ) -> Result<bool, ScopedRoomError> {
        Ok(self
            .rows
            .get(Table::ObjectReclaims, &object_reclaims_key(digest))?
            .is_some_and(|value| reclaim_holds(&value)))
    }

    /// How many live revisions -- every stored create, and every message's
    /// current edit -- this device stores under `digest` (see
    /// [`object_references_key`]).
    pub(in crate::scoped_room) fn object_references(
        &self,
        digest: ChannelObjectCommitmentDigest,
    ) -> Result<u64, ScopedRoomError> {
        Ok(self
            .rows
            .get(
                Table::ObjectReferences,
                &object_references_key(self.room_id, digest),
            )?
            .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
            .map_or(0, u64::from_be_bytes))
    }

    /// Records `operation_id`, a create, as a live revision naming its object
    /// (see [`object_references_key`]), and clears any reclaim row a previous
    /// edit left there: a create keeps its object.
    pub(in crate::scoped_room) fn hold_create_object(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        let Some(operation) = self.operation(row.chain.lane_scope, operation_id)? else {
            return Ok(());
        };
        let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? else {
            return Ok(());
        };
        self.move_object_reference(digest, true)?;
        self.clear_object_reclaim(&operation, digest)
    }

    /// Records `operation_id`, a newly current edit, as a live revision
    /// naming its object.
    pub(in crate::scoped_room) fn hold_current_object(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        if let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? {
            self.move_object_reference(digest, true)?;
        }
        Ok(())
    }

    /// Stops counting `operation_id`, an edit that is no longer a message's
    /// current revision, as a live revision naming its object.
    pub(in crate::scoped_room) fn drop_current_object(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        if let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? {
            self.move_object_reference(digest, false)?;
        }
        Ok(())
    }

    /// Whether `operation_id` is a live revision now: a stored create, or
    /// the current edit of its message.
    fn is_live_revision(&self, operation_id: RoomOperationId) -> Result<bool, ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(false);
        };
        match row.kind {
            ContentKind::Create => Ok(true),
            ContentKind::Edit => {
                let Some(target) = row.target else {
                    return Ok(false);
                };
                let Some(create) = self
                    .content(target)?
                    .filter(|create| create.kind == ContentKind::Create)
                else {
                    return Ok(false);
                };
                let Some(raw) = self.rows.get(Table::Messages, &messages_key(target))? else {
                    return Ok(false);
                };
                let message = MessageRow::decode(&raw, &create)?;
                Ok(message.edit.map(|(_, edit)| edit) == Some(operation_id))
            }
            _ => Ok(false),
        }
    }

    fn move_object_reference(
        &mut self,
        digest: ChannelObjectCommitmentDigest,
        hold: bool,
    ) -> Result<(), ScopedRoomError> {
        let held = self.object_references(digest)?;
        let next = if hold {
            held.saturating_add(1)
        } else {
            held.saturating_sub(1)
        };
        let key = object_references_key(self.room_id, digest);
        if next == 0 {
            self.rows.delete(Table::ObjectReferences, &key);
        } else {
            self.rows
                .put(Table::ObjectReferences, &key, next.to_be_bytes().to_vec());
        }
        Ok(())
    }

    /// Clears `digest`'s superseded reclaim row, which a live revision naming
    /// the object makes stale, or an unreadable verdict another build made,
    /// and queues the object again when it is not held.
    fn clear_object_reclaim(
        &mut self,
        operation: &SignedRoomScopedOperation,
        digest: ChannelObjectCommitmentDigest,
    ) -> Result<(), ScopedRoomError> {
        let Some(reason) = self
            .rows
            .get(Table::ObjectReclaims, &object_reclaims_key(digest))?
        else {
            return Ok(());
        };
        // A superseded edit's reclaim is a decision a live revision undoes,
        // and an older build's unreadable verdict one this build makes
        // again. A purge or prune keeps the object deleted, and an object
        // that does not open stays so under the same digest: fetching it
        // again would only reclaim it again.
        if reason.first() != Some(&(Reclaim::Superseded as u8)) && reclaim_holds(&reason) {
            return Ok(());
        }
        self.rows
            .delete(Table::ObjectReclaims, &object_reclaims_key(digest));
        if !self.app.store().room_scoped_object_exists(digest)?
            && let Some((key, value)) =
                super::super::objects::objectless_row(self.room_id, operation)?
        {
            self.rows.put(Table::Objectless, &key, value);
        }
        Ok(())
    }

    /// Lists the stored publication `operation_id` as one whose object sync still has to fetch,
    /// unless the store holds it.
    pub(super) fn want_object(
        &mut self,
        lane_scope: RoomScopeId,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(operation) = self.operation(lane_scope, operation_id)? else {
            return Ok(());
        };
        let Ok(publication) = decode_scoped_channel_publication(&operation) else {
            return Ok(());
        };
        let digest = derive_channel_object_commitment_digest(&publication.commitment)?;
        if !self.app.store().room_scoped_object_exists(digest)?
            && let Some((key, value)) =
                super::super::objects::objectless_row(self.room_id, &operation)?
        {
            self.rows.put(Table::Objectless, &key, value);
        }
        Ok(())
    }

    /// Reclaims the object of the stored revision `operation_id` (see the
    /// module doc): writes its reclaim row, which deletes the object when
    /// the batch commits. A rate counts what comes in, so no budget is
    /// credited.
    pub(in crate::scoped_room) fn reclaim_object(
        &mut self,
        operation_id: RoomOperationId,
        reason: Reclaim,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? else {
            return Ok(());
        };
        let key = object_reclaims_key(digest);
        if self
            .rows
            .get(Table::ObjectReclaims, &key)?
            .is_some_and(|value| reclaim_holds(&value))
        {
            return Ok(());
        }
        // Space flood #1: the object goes only when no live revision still
        // names it. A superseded edit is not live; an invalid or unreadable
        // object's revision is, so only another live reference keeps that
        // one.
        if reason != Reclaim::Moderated {
            let live = self.object_references(digest)?;
            let own = if matches!(reason, Reclaim::Invalid | Reclaim::Unreadable)
                && self.is_live_revision(operation_id)?
            {
                1
            } else {
                0
            };
            if live > own {
                return Ok(());
            }
        }
        self.rows.put(Table::ObjectReclaims, &key, reason.value());
        Ok(())
    }

    /// Space flood #1, an index rebuild's audit: counts `operation_id`'s
    /// reference to its object when it is a live revision, while the room's
    /// references are rebuilt from the operations and rows held.
    pub(super) fn recount_object_reference(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let live = match row.kind {
            ContentKind::Create => true,
            ContentKind::Edit => self.is_live_revision(operation_id)?,
            _ => false,
        };
        if !live {
            return Ok(());
        }
        let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? else {
            return Ok(());
        };
        self.move_object_reference(digest, true)?;
        if let Some(operation) = self.operation(row.chain.lane_scope, operation_id)? {
            self.clear_object_reclaim(&operation, digest)?;
        }
        Ok(())
    }

    /// Lets the object of `operation_id`, an edit that is its message's
    /// current revision again, be stored once more.
    pub(in crate::scoped_room) fn release_object(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        let Some(operation) = self.operation(row.chain.lane_scope, operation_id)? else {
            return Ok(());
        };
        if let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? {
            // Fetched again on its own: it joins the objectless list.
            self.clear_object_reclaim(&operation, digest)?;
        }
        Ok(())
    }

    /// Charges a new object to its author's channel and Space budgets:
    /// `false`, charging nothing, when it fits either not.
    pub(in crate::scoped_room) fn charge_object(
        &mut self,
        charge: ObjectCharge,
    ) -> Result<bool, ScopedRoomError> {
        let (channel_limit, space_limit) = budget_limits();
        let space = space_budget_topic(self.room_id);
        if self
            .budget(charge.topic, charge.account)?
            .saturating_add(charge.bytes)
            > channel_limit
            || self
                .budget(space, charge.account)?
                .saturating_add(charge.bytes)
                > space_limit
        {
            return Ok(false);
        }
        self.add_to_budget(charge.topic, charge.account, charge.bytes)?;
        self.add_to_budget(space, charge.account, charge.bytes)?;
        Ok(true)
    }

    /// The level of `account`'s budget in `topic` now: the bytes charged,
    /// less what drained since, at the budget's limit per
    /// [`OBJECT_BUDGET_WINDOW_MS`].
    pub(in crate::scoped_room) fn budget(
        &self,
        topic: RoomScopeId,
        account: AccountId,
    ) -> Result<u64, ScopedRoomError> {
        let Some(row) = self.rows.get(
            Table::ObjectBudgets,
            &object_budgets_key(self.room_id, topic, account),
        )?
        else {
            return Ok(0);
        };
        let Ok(row) = <[u8; 16]>::try_from(row.as_slice()) else {
            return Ok(0);
        };
        let level = u64::from_be_bytes(row[..8].try_into().unwrap_or([0; 8]));
        let at_ms = u64::from_be_bytes(row[8..].try_into().unwrap_or([0; 8]));
        let (channel_limit, space_limit) = budget_limits();
        let limit = if topic == space_budget_topic(self.room_id) {
            space_limit
        } else {
            channel_limit
        };
        let elapsed = budget_now_ms().saturating_sub(at_ms);
        let drained = u128::from(elapsed) * u128::from(limit) / u128::from(OBJECT_BUDGET_WINDOW_MS);
        Ok(level.saturating_sub(u64::try_from(drained).unwrap_or(u64::MAX)))
    }

    /// The object bytes of `account`'s across the whole Space this device
    /// retains.
    #[cfg(test)]
    pub(in crate::scoped_room) fn space_budget(
        &self,
        account: AccountId,
    ) -> Result<u64, ScopedRoomError> {
        self.budget(space_budget_topic(self.room_id), account)
    }

    /// Adds `bytes` to the level of `account`'s budget in `topic`, as of now.
    fn add_to_budget(
        &mut self,
        topic: RoomScopeId,
        account: AccountId,
        bytes: u64,
    ) -> Result<(), ScopedRoomError> {
        let next = self.budget(topic, account)?.saturating_add(bytes);
        let key = object_budgets_key(self.room_id, topic, account);
        if next == 0 {
            self.rows.delete(Table::ObjectBudgets, &key);
        } else {
            let mut row = next.to_be_bytes().to_vec();
            row.extend_from_slice(&budget_now_ms().to_be_bytes());
            self.rows.put(Table::ObjectBudgets, &key, row);
        }
        Ok(())
    }

    /// [`Self::settle_winner`], for a test that moves a winner by hand.
    #[cfg(test)]
    pub(in crate::scoped_room) fn settle_winner_for_test(
        &mut self,
        before: Option<(u64, RoomOperationId)>,
        after: Option<(u64, RoomOperationId)>,
    ) -> Result<(), ScopedRoomError> {
        self.settle_winner(before, after)
    }

    /// Queues and drains a recount of `target`'s winning edit under the
    /// reconciliation gate, for a test of the queued runner.
    #[cfg(test)]
    pub(in crate::scoped_room) fn recount_aggregate_for_test(
        &mut self,
        target: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        self.permission_reconciling = true;
        self.queue_aggregate(target, false);
        while !self.run_fallout(usize::MAX)? {}
        Ok(())
    }

    /// Leaves `room_id`'s index and `digest`'s reclaim row as a build one
    /// body-rules version older wrote them, for a test of an app updated with
    /// new body rules and the same index format.
    #[cfg(test)]
    pub(in crate::scoped_room) fn simulate_body_rules_bump_for_test(
        store: &Store,
        room_id: RoomId,
        digest: ChannelObjectCommitmentDigest,
    ) -> Result<(), ScopedRoomError> {
        let key = object_reclaims_key(digest);
        let Some(reason) = store.room_scoped_index_get(Table::ObjectReclaims, &key)? else {
            return Ok(());
        };
        let mut value = vec![reason.first().copied().unwrap_or_default()];
        value.extend((BODY_RULES_VERSION - 1).to_be_bytes());
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        delta.put(Table::ObjectReclaims, &key, &value);
        let meta = read_index_meta(store, room_id).ok_or_else(corrupt)?;
        delta.put(
            Table::IndexMeta,
            &index_meta_key(room_id),
            &IndexMeta {
                body_rules: BODY_RULES_VERSION - 1,
                ..meta
            }
            .encode(),
        );
        store.commit_room_scoped_index(&delta)?;
        Ok(())
    }

    /// [`Self::settle_winner_for_test`] that also writes `after` as the
    /// message's winning edit, for a test that stages a recount.
    #[cfg(test)]
    pub(in crate::scoped_room) fn settle_winner_row_for_test(
        &mut self,
        target: RoomOperationId,
        before: Option<(u64, RoomOperationId)>,
        after: Option<(u64, RoomOperationId)>,
    ) -> Result<(), ScopedRoomError> {
        self.settle_winner(before, after)?;
        let Some(create) = self
            .content(target)?
            .filter(|row| row.kind == ContentKind::Create)
        else {
            return Ok(());
        };
        let mut message = self.message(target, &create)?;
        message.edit = after;
        self.rows
            .put(Table::Messages, &messages_key(target), message.encode());
        Ok(())
    }

    /// Settles the objects of `target`'s edits when its winning edit moves
    /// from `before` to `after`: the old winner's object is reclaimed and the
    /// new one's released (see the module doc).
    pub(super) fn settle_winner(
        &mut self,
        before: Option<(u64, RoomOperationId)>,
        after: Option<(u64, RoomOperationId)>,
    ) -> Result<(), ScopedRoomError> {
        if before == after {
            return Ok(());
        }
        // The live-reference count moves before the old object is reclaimed,
        // so an object the new winner also names stays.
        if let Some((_, old)) = before {
            self.drop_current_object(old)?;
        }
        if let Some((_, new)) = after {
            self.hold_current_object(new)?;
        }
        if let Some((_, old)) = before {
            self.reclaim_object(old, Reclaim::Superseded)?;
        }
        if let Some((_, new)) = after {
            self.release_object(new)?;
        }
        Ok(())
    }
}
