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
//! - **An object that is no message is reclaimed.** The decrypt worker
//!   (`super::super::derived`) opens each revision it derives; one whose
//!   object does not open under its epoch's key, or whose plaintext is no
//!   canonical message body within the body's bounds, is reclaimed. A body
//!   that decodes is within its declared shape: the container's length is
//!   the plaintext's plus a fixed overhead, checked when it opens, and the
//!   body's decoder refuses every byte past its bounded fields.
//! - **A byte budget per author per channel.** Admission charges each
//!   object it stores to `OBJECT_BUDGETS` under (channel topic, author),
//!   one latest-state counter, and stores none past
//!   [`OBJECT_BUDGET_BYTES`]; a reclaim credits what it frees. The budget
//!   bounds this device's storage only: an object it does not store is held
//!   as a publication without its object, which a device may fetch again
//!   once the budget has room. What shows does not depend on it.
//!
//! A reclaim is one `OBJECT_RECLAIMS` row; applying the delta that writes
//! it deletes the object in the same write (`hub_store`), and admission
//! stores no object such a row names.

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelObjectCommitmentDigest, RoomOperationId, RoomScopeId},
};
use hub_store::{object_budgets_key, object_reclaims_key};

use super::*;

/// The most channel-object bytes one author's messages in one channel take
/// on another member's device: 32 MiB, some 100,000 ordinary messages or a
/// thousand of the largest. An honest member never meets it; a flood stops
/// there per channel, whatever its devices.
pub(in crate::scoped_room) const OBJECT_BUDGET_BYTES: u64 = 32 * 1_024 * 1_024;

#[cfg(test)]
thread_local! {
    /// Test-only: a budget this thread's admissions use in place of
    /// [`OBJECT_BUDGET_BYTES`], so a test reaches it with a few objects.
    pub(in crate::scoped_room) static BUDGET_OVERRIDE: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// The budget in force: [`OBJECT_BUDGET_BYTES`], or a test's own.
fn budget_limit() -> u64 {
    #[cfg(test)]
    if let Some(limit) = BUDGET_OVERRIDE.with(std::cell::Cell::get) {
        return limit;
    }
    OBJECT_BUDGET_BYTES
}

/// Why an object was reclaimed (`OBJECT_RECLAIMS`' value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scoped_room) enum Reclaim {
    /// An edit that is not its message's current revision.
    Superseded = 1,
    /// Its object did not open, or its plaintext is no message body.
    Invalid = 2,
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
            self.move_budget(topic, row.chain.lane.account_id, bytes, false)?;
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
        if let Some((digest, _)) = self.publication_object(row.chain.lane_scope, operation_id)? {
            self.rows
                .delete(Table::ObjectReclaims, &object_reclaims_key(digest));
        }
        Ok(())
    }

    /// Charges `bytes` of a new object of `account`'s in `topic` to its
    /// budget: `false`, charging nothing, when they do not fit.
    pub(in crate::scoped_room) fn charge_object(
        &mut self,
        topic: RoomScopeId,
        account: AccountId,
        bytes: u64,
    ) -> Result<bool, ScopedRoomError> {
        let held = self.budget(topic, account)?;
        if held.saturating_add(bytes) > budget_limit() {
            return Ok(false);
        }
        self.move_budget(topic, account, bytes, true)?;
        Ok(true)
    }

    /// The object bytes of `account`'s in `topic` this device retains.
    pub(in crate::scoped_room) fn budget(
        &self,
        topic: RoomScopeId,
        account: AccountId,
    ) -> Result<u64, ScopedRoomError> {
        Ok(self
            .rows
            .get(Table::ObjectBudgets, &object_budgets_key(topic, account))?
            .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
            .map_or(0, u64::from_be_bytes))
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
        let key = object_budgets_key(topic, account);
        if next == 0 {
            self.rows.delete(Table::ObjectBudgets, &key);
        } else {
            self.rows
                .put(Table::ObjectBudgets, &key, next.to_be_bytes().to_vec());
        }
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
        if let Some((_, old)) = before {
            self.reclaim_object(old, Reclaim::Superseded)?;
        }
        if let Some((_, new)) = after {
            self.release_object(new)?;
        }
        Ok(())
    }
}
