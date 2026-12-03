//! Bounded synchronous group commits. I01: every result follows one Immediate
//! commit; a refused request contributes no writes and later requests continue.

use hub_core::{
    bounded::BoundedBytes,
    codec::{encode_canonical_body, encode_wire_frame},
    mailbox::{
        inbox::Ack,
        ops::{FrameKind, MailboxFrame},
        replies::{AckReply, GrantBatchReply, PushWakeReply, PutReply, RecordPutReply},
        requests::{GrantBatch, PushSet, Put, RecordPut, SiblingWake, SpaceWake},
    },
};

use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    records::RecordMutation, transaction::WriteTransaction,
};

/// Maximum number of ready mutations in one group.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_GROUP_MUTATIONS: usize = 32;
/// Maximum complete framed request bytes in one group.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_GROUP_BYTES: usize = 1_048_576;
/// Maximum adapter collection delay from the first ready mutation, in milliseconds.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MAX_GROUP_DELAY_MS: u64 = 5;

/// A fully decoded mutation ready for the synchronous worker.
pub struct ReadyMutation {
    /// Transport-owned connection/request proof context.
    pub context: RequestContext,
    /// Previously authenticated reader, if required by this operation.
    pub actor: Option<Actor>,
    /// The requested mutation; current authority is rechecked while applying it.
    pub request: MutationRequest,
}

/// Mutations sharing the message-store durability boundary.
/// Roster/signup operations also advance a separate ledger and run individually.
/// RequestPut runs separately after preverification in the bounded work pool.
pub enum MutationRequest {
    /// Ordinary or own-history custody admission.
    Put(Put),
    /// Slot-isolated pending-bit updates.
    Ack(Ack),
    /// Complete current and retired grant decisions.
    Grants(GrantBatch),
    /// One encrypted publication page.
    Record(RecordPut),
    /// Caller-slot R5 registration replacement or clearing.
    Push(PushSet),
    /// Content-free, coalesced sibling wake.
    Wake(SiblingWake),
    /// Endpoint-authorized content-free Space wake.
    SpaceWake(SpaceWake),
}

/// A successful member result, still subject to the enclosing durable commit.
pub enum MutationReply {
    /// Custody commitment for ordinary or request traffic.
    Put(PutReply),
    /// Durable acknowledgement processing.
    Ack(AckReply),
    /// Per-decision grant outcomes.
    Grants(GrantBatchReply),
    /// Publication page status.
    Record(RecordPutReply),
    /// Bounded push/wake outcome.
    Push(PushWakeReply),
}

impl ReadyMutation {
    /// Exact complete Hub frame size charged to the group limit.
    pub fn framed_bytes(&self) -> Result<usize> {
        let (kind, body) = match &self.request {
            MutationRequest::Put(body) => (FrameKind::PUT, encode_canonical_body(body)?),
            MutationRequest::Ack(body) => (FrameKind::ACK, encode_canonical_body(body)?),
            MutationRequest::Grants(body) => (FrameKind::GRANT_BATCH, encode_canonical_body(body)?),
            MutationRequest::Record(body) => (FrameKind::RECORD_PUT, encode_canonical_body(body)?),
            MutationRequest::Push(body) => (FrameKind::PUSH_SET, encode_canonical_body(body)?),
            MutationRequest::Wake(body) => (FrameKind::SIBLING_WAKE, encode_canonical_body(body)?),
            MutationRequest::SpaceWake(body) => {
                (FrameKind::SPACE_WAKE, encode_canonical_body(body)?)
            }
        };
        Ok(encode_wire_frame(&MailboxFrame {
            kind,
            request_id: self.context.request_id,
            payload: BoundedBytes::new(body).map_err(|_| StoreError::Malformed)?,
            ext: Default::default(),
        })?
        .len())
    }

    fn actor(&self) -> Result<&Actor> {
        self.actor.as_ref().ok_or(StoreError::Auth)
    }
}

impl Store {
    /// Applies an already-ready group without waiting or network I/O.
    ///
    /// The adapter bounds collection by five milliseconds. Results retain input
    /// order. A commit failure returns one overall error and releases no successes.
    pub fn commit_group(
        &self,
        sample: ClockSample,
        ready: &[ReadyMutation],
    ) -> Result<StoreCommit<Vec<Result<MutationReply>>>> {
        if ready.is_empty() || ready.len() > MAX_GROUP_MUTATIONS {
            return Err(StoreError::Malformed);
        }
        let bytes = ready.iter().try_fold(0_usize, |sum, item| {
            sum.checked_add(item.framed_bytes()?)
                .ok_or(StoreError::Malformed)
        })?;
        if bytes > MAX_GROUP_BYTES {
            return Err(StoreError::Malformed);
        }
        self.write(sample, false, |tx, now| {
            let mut results = Vec::with_capacity(ready.len());
            for item in ready {
                // Record cache cleanup is a committed maintenance outcome, even
                // when this page is deferred; it does not accept that page.
                match self.apply_group_member(tx, sample, now, item) {
                    // MS-3: a member that grows protected data where the disk
                    // has no reserve left, or inbox bodies where it has no body
                    // floor left, fails alone before it is accepted, so the
                    // rest of the group still commits.
                    Ok(_) if !self.member_has_headroom(tx)? => {
                        tx.reject_request()?;
                        results.push(Err(StoreError::Full));
                    }
                    Ok(result) => {
                        tx.accept_request()?;
                        results.push(result);
                    }
                    Err(error) if error.is_storage_failure() => return Err(error),
                    Err(error) => {
                        tx.reject_request()?;
                        results.push(Err(error));
                    }
                }
            }
            Ok(results)
        })
    }

    /// Whether the group can still commit with the current member: always for
    /// a member that grows nothing protected and no inbox body; for one that
    /// does, whether the message disk keeps the whole group's reserve after the
    /// whole group so far.
    fn member_has_headroom(&self, tx: &WriteTransaction) -> Result<bool> {
        if !tx.request_protected()? && !tx.request_grows_bodies()? {
            return Ok(true);
        }
        let _protection = self.message_disk.protect(self.message_reserve(tx)?);
        match self.message_disk.check_write(tx.preflight_bytes()?) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::StorageFull => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn apply_group_member(
        &self,
        tx: &WriteTransaction,
        sample: ClockSample,
        now: u64,
        item: &ReadyMutation,
    ) -> Result<Result<MutationReply>> {
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeGroupMember)?;
        if matches!(
            item.request,
            MutationRequest::Put(_) | MutationRequest::Record(_)
        ) {
            self.time(sample, true)?;
        }
        let context = &item.context;
        let result = match &item.request {
            MutationRequest::Put(body) => {
                MutationReply::Put(self.put_tx(tx, item.actor.as_ref(), context, body, now)?)
            }
            MutationRequest::Ack(body) => {
                MutationReply::Ack(self.ack_tx(tx, item.actor()?, context, body, now)?)
            }
            MutationRequest::Grants(body) => {
                match self.grant_batch_tx(tx, item.actor()?, context, body, now)? {
                    Some(reply) => MutationReply::Grants(reply),
                    None => return Ok(Err(StoreError::RetryLater)),
                }
            }
            MutationRequest::Push(body) => {
                MutationReply::Push(self.push_set_tx(tx, item.actor()?, context, body, now)?)
            }
            MutationRequest::Wake(body) => {
                MutationReply::Push(self.sibling_wake_tx(tx, item.actor()?, context, body, now)?)
            }
            MutationRequest::SpaceWake(body) => {
                MutationReply::Push(self.space_wake_tx(tx, context, body, now)?)
            }
            MutationRequest::Record(body) => {
                match self.record_put_tx(tx, item.actor()?, context, body, now)? {
                    RecordMutation::Applied(reply) => MutationReply::Record(reply),
                    RecordMutation::Deferred => return Ok(Err(StoreError::RetryLater)),
                }
            }
        };
        Ok(Ok(result))
    }
}

#[cfg(test)]
pub(crate) mod tests;
