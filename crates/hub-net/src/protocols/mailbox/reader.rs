//! Connection-bound reader methods and complete multi-result Get validation.

use super::{ClientError, MailboxSession, session::decode_received};
use hub_core::codec::CanonicalBody;
use hub_core::mailbox_next::{inbox, ops::FrameKind, replies, requests};

/// Conservative complete Auth reply bound, including reserved envelope extensions.
pub const AUTH_REPLY_WIRE_BYTES: usize = replies::AuthReply::MAX_BODY_BYTES
    + hub_core::mailbox_next::ops::MailboxFrame::MAX_WIRE_OVERHEAD_BYTES;

#[derive(PartialEq, Eq)]
pub(super) struct Authentication {
    role: requests::AuthRole,
    allocation: hub_core::mailbox_next::ids::AllocationId,
    slot: hub_core::mailbox_next::ids::SlotId,
}

/// Successful Auth on this exact connection. The service still rechecks revocation per operation.
#[derive(Clone)]
pub struct AuthenticatedReader {
    session: MailboxSession,
    role: requests::AuthRole,
    reply: replies::AuthReply,
}
impl MailboxSession {
    /// Refreshes Auth on this connection; a different reader requires another connection.
    pub async fn authenticate(
        &self,
        id: [u8; 16],
        request: &requests::Auth,
    ) -> Result<AuthenticatedReader, ClientError> {
        self.authenticate_bounded(id, request, AUTH_REPLY_WIRE_BYTES)
            .await
    }
    /// Refreshes Auth within a complete response-wire allowance supplied by a
    /// finite application opportunity. Oversized declarations fail before body
    /// allocation; caller cancellation preserves the same identity-only cache rule.
    pub async fn authenticate_bounded(
        &self,
        id: [u8; 16],
        request: &requests::Auth,
        wire_bytes: usize,
    ) -> Result<AuthenticatedReader, ClientError> {
        if wire_bytes < AUTH_REPLY_WIRE_BYTES {
            return Err(ClientError::Capacity);
        }
        let mut cached = self.0.authentication.lock().await;
        let identity = Authentication {
            role: request.role,
            allocation: request.allocation,
            slot: request.slot,
        };
        if cached.as_ref().is_some_and(|current| *current != identity) {
            return Err(ClientError::Authentication);
        }
        let reply = self
            .request_bounded(id, FrameKind::AUTH, request, AUTH_REPLY_WIRE_BYTES)
            .await?;
        *cached = Some(identity);
        Ok(AuthenticatedReader {
            session: self.clone(),
            role: request.role,
            reply,
        })
    }
}

impl AuthenticatedReader {
    /// Role successfully authenticated on this exact connection.
    pub const fn role(&self) -> requests::AuthRole {
        self.role
    }
    /// Last successful Auth reconciliation hints, not a substitute for per-operation authorization.
    pub const fn authentication_reply(&self) -> &replies::AuthReply {
        &self.reply
    }
    /// Exact connection used for exporter-bound command signing.
    pub const fn session(&self) -> &MailboxSession {
        &self.session
    }
    fn require_slot(&self) -> Result<(), ClientError> {
        if self.role != requests::AuthRole::SLOT {
            return Err(ClientError::Authentication);
        }
        Ok(())
    }
    /// Applies the exact bounded grant batch and preserves one result per requested grant.
    pub async fn grant_batch(
        &self,
        id: [u8; 16],
        request: &requests::GrantBatch,
    ) -> Result<replies::GrantBatchReply, ClientError> {
        self.require_slot()?;
        let reply: replies::GrantBatchReply = self
            .session
            .request(id, FrameKind::GRANT_BATCH, request)
            .await?;
        if reply.results.len() != request.grants.len() {
            return Err(self.session.unexpected_reply());
        }
        for (sent, result) in request
            .grants
            .as_slice()
            .iter()
            .zip(reply.results.as_slice())
        {
            if sent.decode_preserving_unknown()?.0.id != result.decode()?.id {
                return Err(self.session.unexpected_reply());
            }
        }
        Ok(reply)
    }
    /// Publishes one immutable candidate page and checks its echoed record identity.
    pub async fn record_put(
        &self,
        id: [u8; 16],
        request: &requests::RecordPut,
    ) -> Result<replies::RecordPutReply, ClientError> {
        self.require_slot()?;
        let reply: replies::RecordPutReply = self
            .session
            .request(id, FrameKind::RECORD_PUT, request)
            .await?;
        if reply.record_id != request.head.decode()?.record_id {
            return Err(self.session.unexpected_reply());
        }
        Ok(reply)
    }
    /// Reads owned recovery/policy/authority pages, or an explicitly supplied read proof.
    pub async fn record_get(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
    ) -> Result<replies::RecordGetReply, ClientError> {
        self.session.record_page(id, request).await
    }
    /// Owner-authenticated exact guarded RecordGet response within a complete-wire budget.
    pub async fn record_get_exact(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
        wire_bytes: usize,
    ) -> Result<super::ReceivedFrames, ClientError> {
        self.session
            .record_page_exact(id, request, wire_bytes)
            .await
    }
    /// Sends a complete grant-zero own-history copy using this authenticated slot's proof.
    pub async fn put(
        &self,
        id: [u8; 16],
        request: &requests::Put,
    ) -> Result<replies::PutReply, ClientError> {
        self.require_slot()?;
        self.session.request(id, FrameKind::PUT, request).await
    }
    /// Queries exact retained identities with this slot's grant-zero proof or a contact proof.
    pub async fn status(
        &self,
        id: [u8; 16],
        request: &requests::Status,
    ) -> Result<replies::StatusReply, ClientError> {
        self.require_slot()?;
        self.session.status_reply(id, request).await
    }
    /// Returns a nonconsuming bounded header page and validates its continuation hint.
    pub async fn pending(
        &self,
        id: [u8; 16],
        request: &inbox::Pending,
    ) -> Result<replies::PendingReply, ClientError> {
        self.require_slot()?;
        let reply: replies::PendingReply = self
            .session
            .request(id, FrameKind::PENDING, request)
            .await?;
        if reply.items.len() > usize::from(request.limit)
            || reply.next_after < request.after_seq
            || (reply.more && reply.next_after == request.after_seq)
        {
            return Err(self.session.unexpected_reply());
        }
        for item in reply.items.as_slice() {
            let item = item.decode()?;
            if item.seq <= request.after_seq || item.seq > reply.next_after {
                return Err(self.session.unexpected_reply());
            }
        }
        Ok(reply)
    }
    /// Requires one ordered Get result per requested ID and exact final-frame/EOF binding.
    /// Per-item Error frames remain local to their original ordinal. A single
    /// ERROR followed by EOF is a top-level refusal for both one and many IDs;
    /// an unsupported ERROR payload conveys only Unsupported.
    pub async fn get(
        &self,
        id: [u8; 16],
        request: &inbox::Get,
    ) -> Result<Vec<Result<replies::GetReply, ClientError>>, ClientError> {
        self.require_slot()?;
        let frame = self.session.frame(id, FrameKind::GET, request)?;
        let replies = self.session.exchange(frame, request.ids.len()).await?;
        if replies.frames().len() == 1
            && let Some(reply) = replies.frames().first()
            && reply.frame.kind == FrameKind::ERROR
        {
            return Err(
                match decode_received::<replies::GetReply>(reply, id, FrameKind::GET) {
                    Err(error) => error,
                    Ok(_) => self.session.unexpected_reply(),
                },
            );
        }
        let mut results = Vec::with_capacity(replies.frames().len());
        let mut remaining =
            usize::try_from(request.byte_budget).map_err(|_| ClientError::Capacity)?;
        for (index, (frame, requested)) in replies
            .frames()
            .iter()
            .zip(request.ids.as_slice())
            .enumerate()
        {
            let reply: replies::GetReply = match decode_received(frame, id, FrameKind::GET) {
                Ok(reply) => reply,
                Err(error) => {
                    results.push(Err(error));
                    continue;
                }
            };
            if usize::from(reply.index) != index
                || reply.id != *requested
                || reply.last != (index + 1 == request.ids.len())
            {
                return Err(self.session.unexpected_reply());
            }
            if let Some(copy) = &reply.copy {
                remaining = remaining
                    .checked_sub(copy.as_bytes().len())
                    .ok_or_else(|| self.session.unexpected_reply())?;
            }
            results.push(Ok(reply));
        }
        Ok(results)
    }
    /// Acknowledges only this slot's dispositions and checks the echoed processed count.
    pub async fn ack(
        &self,
        id: [u8; 16],
        request: &inbox::Ack,
    ) -> Result<replies::AckReply, ClientError> {
        self.require_slot()?;
        let reply: replies::AckReply = self.session.request(id, FrameKind::ACK, request).await?;
        if usize::from(reply.processed) != request.entries.len() {
            return Err(self.session.unexpected_reply());
        }
        Ok(reply)
    }
    /// Replaces or removes only this slot's existing R5 registration.
    pub async fn push_set(
        &self,
        id: [u8; 16],
        request: &requests::PushSet,
    ) -> Result<replies::PushWakeReply, ClientError> {
        self.require_slot()?;
        self.session.request(id, FrameKind::PUSH_SET, request).await
    }
    /// Requests a bounded content-free sibling wake without creating mailbox payload records.
    pub async fn sibling_wake(
        &self,
        id: [u8; 16],
        request: &requests::SiblingWake,
    ) -> Result<replies::PushWakeReply, ClientError> {
        self.require_slot()?;
        self.session
            .request(id, FrameKind::SIBLING_WAKE, request)
            .await
    }
}
