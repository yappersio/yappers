//! One exact connection's exporter, active requests and reader authentication cache.

use super::{ClientError, ReceiveBudget, SessionBinding, binding::ActiveRequests, framing};

mod exchange;
use crate::protocols::connection_pool::PooledRequest;
use crate::{HubConnection, ScopedLink};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::ErrorReply,
        frame_decode::{DecodedMailboxFrame, PayloadStatus},
        ops::{FrameKind, MailboxFrame},
    },
};
use std::{
    fmt,
    sync::{Arc, Mutex},
};

pub(super) struct SessionInner {
    pub(super) link: Arc<dyn ScopedLink>,
    pub(super) binding: SessionBinding,
    pub(super) budget: ReceiveBudget,
    pub(super) active: ActiveRequests,
    pub(super) authentication: tokio::sync::Mutex<Option<super::reader::Authentication>>,
    pub(super) connection: Option<Arc<HubConnection>>,
    pub(super) lease: Mutex<Option<PooledRequest>>,
}
impl SessionInner {
    fn invalidate(&self) {
        if let Ok(mut lease) = self.lease.lock()
            && let Some(lease) = lease.take()
        {
            lease.finish(false);
        }
    }
}
impl Drop for SessionInner {
    fn drop(&mut self) {
        if let Ok(lease) = self.lease.get_mut()
            && let Some(lease) = lease.take()
        {
            lease.finish(true);
        }
    }
}

/// Cloneable mailbox connection. Clones share Auth state, exporter and active IDs.
#[derive(Clone)]
pub struct MailboxSession(pub(super) Arc<SessionInner>);
impl fmt::Debug for MailboxSession {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("MailboxSession([REDACTED])")
    }
}
impl MailboxSession {
    /// Creates a session on an already authenticated transport seam, including MemoryNetwork.
    /// Production callers use MailboxClient, which supplies the bounded Hub adapter.
    pub fn from_link(
        local_endpoint: [u8; 32],
        link: Arc<dyn ScopedLink>,
        budget: ReceiveBudget,
    ) -> Result<Self, ClientError> {
        let binding = SessionBinding::for_client(local_endpoint, link.as_ref())?;
        let budget = budget.for_connection(&binding)?;
        Ok(Self(Arc::new(SessionInner {
            link,
            binding,
            budget,
            active: ActiveRequests::default(),
            authentication: tokio::sync::Mutex::new(None),
            connection: None,
            lease: Mutex::new(None),
        })))
    }
    /// Connection-bound material used to construct exact command signatures before sending.
    pub fn binding(&self) -> &SessionBinding {
        &self.0.binding
    }

    pub(super) fn unexpected_reply(&self) -> ClientError {
        self.0.invalidate();
        ClientError::UnexpectedReply
    }

    pub(super) async fn request<Q: CanonicalBody, R: CanonicalBody>(
        &self,
        id: [u8; 16],
        kind: FrameKind,
        body: &Q,
    ) -> Result<R, ClientError> {
        self.request_bounded(id, kind, body, framing::RESPONSE_WIRE_BYTES)
            .await
    }
    pub(super) async fn request_bounded<Q: CanonicalBody, R: CanonicalBody>(
        &self,
        id: [u8; 16],
        kind: FrameKind,
        body: &Q,
        wire_bytes: usize,
    ) -> Result<R, ClientError> {
        let frame = self.frame(id, kind, body)?;
        let replies = self.exchange_bounded(frame, 1, wire_bytes).await?;
        let reply = replies
            .frames()
            .first()
            .ok_or(ClientError::UnexpectedReply)?;
        let result = decode_received(reply, id, kind);
        if result
            .as_ref()
            .err()
            .is_some_and(exchange::invalidates_connection)
        {
            self.0.invalidate();
        }
        result
    }

    /// #170: one endpoint-authorized Space wake over this connection. Unlike
    /// the slot operations, it needs no AUTH: the grant names the endpoint.
    pub async fn space_wake(
        &self,
        id: [u8; 16],
        request: &hub_core::mailbox::requests::SpaceWake,
    ) -> Result<hub_core::mailbox::replies::PushWakeReply, ClientError> {
        self.request(id, FrameKind::SPACE_WAKE, request).await
    }

    pub(super) fn frame<Q: CanonicalBody>(
        &self,
        id: [u8; 16],
        kind: FrameKind,
        body: &Q,
    ) -> Result<MailboxFrame, ClientError> {
        Ok(MailboxFrame {
            kind,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(body)?)
                .map_err(|_| ClientError::Capacity)?,
            ext: Default::default(),
        })
    }
}

pub(super) fn decode_received<R: CanonicalBody>(
    decoded: &DecodedMailboxFrame,
    id: [u8; 16],
    kind: FrameKind,
) -> Result<R, ClientError> {
    match &decoded.payload {
        PayloadStatus::Known => decode_reply(&decoded.frame, id, kind),
        PayloadStatus::Unknown { .. } => Err(ClientError::Unsupported),
        PayloadStatus::Malformed(_) => match decoded.frame.payload_status() {
            PayloadStatus::Malformed(error) => Err(error.into()),
            _ => Err(ClientError::UnexpectedReply),
        },
    }
}

pub(super) fn remote_error(frame: &MailboxFrame) -> Result<ClientError, ClientError> {
    if frame.kind != FrameKind::ERROR {
        return Err(ClientError::UnexpectedReply);
    }
    let error = decode_canonical_body::<ErrorReply>(frame.payload.as_slice())?;
    Ok(ClientError::Refused {
        code: error.code,
        retry_after_ms: error.retry_after_ms,
        current_revision: error.current_revision,
        unsupported_kind: error.unsupported_kind,
    })
}

pub(super) fn decode_reply<R: CanonicalBody>(
    frame: &MailboxFrame,
    id: [u8; 16],
    kind: FrameKind,
) -> Result<R, ClientError> {
    if frame.request_id != id {
        return Err(ClientError::UnexpectedReply);
    }
    if frame.kind == FrameKind::ERROR {
        return Err(remote_error(frame)?);
    }
    if frame.kind.code() != kind.code() | 0x80 {
        return Err(ClientError::UnexpectedReply);
    }
    Ok(decode_canonical_body(frame.payload.as_slice())?)
}

pub(super) fn response_limit(frame: &MailboxFrame) -> Result<usize, ClientError> {
    if frame.kind != FrameKind::GET {
        return Ok(framing::RESPONSE_WIRE_BYTES);
    }
    let request =
        match decode_canonical_body::<hub_core::mailbox::inbox::Get>(frame.payload.as_slice()) {
            Ok(request) => request,
            // Unsupported or malformed requests can only receive a small refusal.
            Err(_) => return Ok(framing::REPLY_OVERHEAD_BYTES),
        };
    usize::try_from(request.byte_budget)
        .map_err(|_| ClientError::Capacity)?
        .checked_add(
            request
                .ids
                .len()
                .checked_mul(framing::REPLY_OVERHEAD_BYTES)
                .ok_or(ClientError::Capacity)?,
        )
        .map(|limit| limit.min(framing::RESPONSE_WIRE_BYTES))
        .ok_or(ClientError::Capacity)
}
