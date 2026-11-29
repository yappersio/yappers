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
//!   device's clock (never-brick SP-2, owner decision 2026-11-29: no
//!   lifetime per-member budget): a rate, not a count, so a prolific author
//!   is never silenced for good. Past either, the object is not stored yet:
//!   its publication joins the objectless list, and sync fetches it again on
//!   a later pass, once the level has drained. A reclaim, a purge's or
//!   prune's deletion and an unopened app room's drop credit both for each
//!   object the store held; an index rebuild charges them again from the
//!   objects held, in the pass that rebuilds. The rates bound this device's
//!   intake only. What shows does not depend on them.
//!
//! [`MESSAGE_TEXT_CHARS`]: hub_core::limits::MESSAGE_TEXT_CHARS
//!
//! A reclaim is one `OBJECT_RECLAIMS` row; applying the delta that writes
//! it deletes the object in the same write (`hub_store`), and admission
//! stores no object such a row names.

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelObjectCommitmentDigest, RoomId, RoomOperationId, RoomScopeId},
};
use hub_store::{object_budgets_key, object_reclaims_key};

use super::*;

/// The most channel-object bytes one author's messages in one channel take
/// on another member's device: 32 MiB, some 100,000 ordinary messages or a
/// thousand of the largest. An honest member never meets it; a flood stops
/// there per channel, whatever its devices.
pub(in crate::scoped_room) const OBJECT_BUDGET_BYTES: u64 = 32 * 1_024 * 1_024;

/// The most channel-object bytes one author's messages take across a whole
/// Space on another member's device: 256 MiB, eight channels' worth at the
/// channel budget. It stops a flood spread over many channels, which the
/// channel budget alone multiplies.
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

/// One object an author's budgets are charged or credited for.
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
    /// Its object did not open, or its plaintext is no message body.
    Invalid = 2,
    /// A purge or prune covers it (P-MODERATION-SCALE).
    Moderated = 3,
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
            .is_some())
    }

    /// Reclaims the object of the stored revision `operation_id` (see the
    /// module doc): writes its reclaim row, which deletes the object when
    /// the batch commits, and credits its author's budget when this store
    /// held it.
    pub(in crate::scoped_room) fn reclaim_object(
        &mut self,
        operation_id: RoomOperationId,
        reason: Reclaim,
    ) -> Result<(), ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(());
        };
        let Some((digest, bytes)) = self.publication_object(row.chain.lane_scope, operation_id)?
        else {
            return Ok(());
        };
        let key = object_reclaims_key(digest);
        if self.rows.get(Table::ObjectReclaims, &key)?.is_some() {
            return Ok(());
        }
        self.rows
            .put(Table::ObjectReclaims, &key, vec![reason as u8]);
        if self.app.store().room_scoped_object_exists(digest)? {
            let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
            self.credit_object(ObjectCharge {
                topic,
                account: row.chain.lane.account_id,
                bytes,
            })?;
        }
        Ok(())
    }

    /// Space flood #1, an index rebuild's audit: charges another account's
    /// stored publication
    /// `operation_id`'s object, when this store holds it, to its author's
    /// budgets, whatever their bound -- the counters are rebuilt from the
    /// objects held, in the pass that rebuilds them.
    pub(super) fn recharge_object(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        // No caps on self actions: the local account's own objects are never
        // charged, here as at admission, so a rebuild leaves its own
        // messages' budgets untouched.
        let account = row.chain.lane.account_id;
        if account
            == self
                .app
                .scoped_room_runtime
                .local_account_id(self.app.store())?
        {
            return Ok(());
        }
        let Some((digest, bytes)) = self.publication_object(row.chain.lane_scope, operation_id)?
        else {
            return Ok(());
        };
        if !self.app.store().room_scoped_object_exists(digest)? {
            return Ok(());
        }
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        self.move_budget(topic, account, bytes, true)?;
        self.move_budget(space_budget_topic(self.room_id), account, bytes, true)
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
            self.rows
                .delete(Table::ObjectReclaims, &object_reclaims_key(digest));
            // Fetched again on its own: it joins the objectless list.
            if !self.app.store().room_scoped_object_exists(digest)?
                && let Some((key, value)) =
                    super::super::objects::objectless_row(self.room_id, &operation)?
            {
                self.rows.put(Table::Objectless, &key, value);
            }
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
        self.move_budget(charge.topic, charge.account, charge.bytes, true)?;
        self.move_budget(space, charge.account, charge.bytes, true)?;
        Ok(true)
    }

    /// Credits both budgets of the author of an object this store held and
    /// no longer holds.
    pub(in crate::scoped_room) fn credit_object(
        &mut self,
        charge: ObjectCharge,
    ) -> Result<(), ScopedRoomError> {
        self.move_budget(charge.topic, charge.account, charge.bytes, false)?;
        self.move_budget(
            space_budget_topic(self.room_id),
            charge.account,
            charge.bytes,
            false,
        )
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

    fn move_budget(
        &mut self,
        topic: RoomScopeId,
        account: AccountId,
        bytes: u64,
        charge: bool,
    ) -> Result<(), ScopedRoomError> {
        let held = self.budget(topic, account)?;
        let next = if charge {
            held.saturating_add(bytes)
        } else {
            held.saturating_sub(bytes)
        };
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
        if let Some((_, old)) = before {
            self.reclaim_object(old, Reclaim::Superseded)?;
        }
        if let Some((_, new)) = after {
            self.release_object(new)?;
        }
        Ok(())
    }
}
