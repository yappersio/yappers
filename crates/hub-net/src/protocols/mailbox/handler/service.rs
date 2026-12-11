//! Owned byte reservations cross service queues and blocking jobs with their payloads.

use super::{
    ClientError, ServiceError, SessionBinding,
    budget::{ConnectionBudget, ResponsePermit},
    framing::ReceivePermit,
    response::EncodedResponse,
};
use hub_core::mailbox::{
    ids::CopyId,
    ops::{FrameKind, MailboxFrame},
};
use std::{fmt, future::Future, sync::Arc};
use tokio::io::AsyncWrite;

/// Fully received known request. Its receive reservation travels with queued work.
/// Only the handler constructs this boundary after EOF, before authorization.
pub struct ServiceRequest {
    frame: MailboxFrame,
    received_wire_bytes: usize,
    resources: RequestResources,
}
impl ServiceRequest {
    pub(super) fn new(
        frame: MailboxFrame,
        received_wire_bytes: usize,
        receive: ReceivePermit,
        response: ResponseContext,
    ) -> Self {
        Self {
            frame,
            received_wire_bytes,
            resources: RequestResources {
                receive: RequestReceiveGuard { _permit: receive },
                response,
            },
        }
    }
    /// Borrows the received known envelope without releasing its byte reservations.
    pub fn frame(&self) -> &MailboxFrame {
        &self.frame
    }
    /// Transfers the known envelope, complete received wire bytes and byte guards.
    /// Keep the receive guard until all raw/decoded request allocations are dropped.
    pub fn into_parts(self) -> (MailboxFrame, usize, RequestResources) {
        (self.frame, self.received_wire_bytes, self.resources)
    }
}

/// Request byte ownership and the only capability for preparing its bounded reply.
pub struct RequestResources {
    receive: RequestReceiveGuard,
    response: ResponseContext,
}
impl RequestResources {
    /// Transfers byte ownership to queued or blocking work. Prepare the response
    /// before releasing operation admission or delivering a completed outcome.
    pub fn into_parts(self) -> (RequestReceiveGuard, ResponseContext) {
        (self.receive, self.response)
    }
}

/// Owns received bytes across cancellation until the last request allocation is dropped.
pub struct RequestReceiveGuard {
    _permit: ReceivePermit,
}

/// Immutable response binding and scoped byte allowance for one admitted request.
#[derive(Clone)]
pub struct ResponseContext {
    id: [u8; 16],
    kind: FrameKind,
    get_ids: Arc<[CopyId]>,
    maximum: usize,
    budget: ConnectionBudget,
    account: Option<[u8; 32]>,
    binding: Arc<()>,
}
impl ResponseContext {
    pub(super) fn new(
        id: [u8; 16],
        kind: FrameKind,
        get_ids: Vec<CopyId>,
        maximum: usize,
        budget: &ConnectionBudget,
        account: Option<[u8; 32]>,
    ) -> Self {
        Self {
            id,
            kind,
            get_ids: get_ids.into(),
            maximum,
            budget: budget.clone(),
            account,
            binding: Arc::new(()),
        }
    }
    /// Encodes and validates once, then reserves exact complete wire bytes.
    /// Run this synchronously inside admitted work before releasing its scheduling
    /// lease or sending its outcome. Capacity refusal conveys no wire success.
    pub fn prepare(self, frames: Vec<MailboxFrame>) -> Result<ServiceResponse, ServiceError> {
        let encoded = EncodedResponse::prepare(
            frames,
            self.id,
            self.kind,
            self.get_ids.len().max(1),
            &self.get_ids,
            self.maximum,
        )
        .map_err(preparation_error)?;
        let permit = self
            .budget
            .reserve(encoded.bytes(), self.account)
            .map_err(preparation_error)?;
        Ok(ServiceResponse {
            encoded,
            _permit: permit,
            binding: self.binding,
        })
    }
}

fn preparation_error(error: ClientError) -> ServiceError {
    if matches!(error, ClientError::Capacity) {
        ServiceError::Capacity
    } else {
        ServiceError::InvalidResponse
    }
}

/// Prepared response whose exact encoded bytes remain charged through queueing and writing.
pub struct ServiceResponse {
    encoded: EncodedResponse,
    _permit: ResponsePermit,
    binding: Arc<()>,
}
impl ServiceResponse {
    /// Complete prepared wire size in bytes, including all house frame headers.
    pub const fn encoded_bytes(&self) -> usize {
        self.encoded.bytes()
    }
    pub(super) async fn write<W: AsyncWrite + Unpin + Send + ?Sized>(
        self,
        writer: &mut W,
        context: &ResponseContext,
    ) -> Result<(), ClientError> {
        if !Arc::ptr_eq(&self.binding, &context.binding) {
            return Err(ClientError::UnexpectedReply);
        }
        let Self {
            encoded, _permit, ..
        } = self;
        // MBX-17: a reply that stalls while another needs its room gives the room back;
        // writing it ends there and its reader asks again.
        let progress = _permit.progress();
        tokio::select! {
            written = encoded.write(writer, &progress) => written?,
            () = progress.revoked() => return Err(ClientError::Capacity),
        }
        drop(_permit);
        Ok(())
    }
}

/// Service boundary with one connection-local actor container shared by its streams.
pub trait MailboxService: Send + Sync + fmt::Debug + 'static {
    /// Service-owned authentication state; supports concurrent bounded streams.
    type Session: Send + Sync;
    /// Installs transport bindings only; authorization still requires Auth/proofs.
    fn session(&self, binding: SessionBinding) -> Self::Session;
    /// Authenticated allocation whose fair response share this request uses, if any.
    fn response_account(&self, _session: &Self::Session) -> Option<[u8; 32]> {
        None
    }
    /// Whether the store counts `account` as established (MB-2): only then are its
    /// endpoints named as known peers and served from the established reserves.
    fn is_established(&self, _account: [u8; 32]) -> bool {
        false
    }
    /// Executes received work and prepares its charged reply before releasing
    /// scheduling admission. Request byte ownership must reach all blocking work.
    fn handle(
        &self,
        session: &Self::Session,
        request: ServiceRequest,
    ) -> impl Future<Output = Result<ServiceResponse, ServiceError>> + Send;
}
impl<S: MailboxService> MailboxService for Arc<S> {
    type Session = S::Session;
    fn session(&self, binding: SessionBinding) -> Self::Session {
        self.as_ref().session(binding)
    }
    fn response_account(&self, session: &Self::Session) -> Option<[u8; 32]> {
        self.as_ref().response_account(session)
    }
    fn is_established(&self, account: [u8; 32]) -> bool {
        self.as_ref().is_established(account)
    }
    async fn handle(
        &self,
        session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        self.as_ref().handle(session, request).await
    }
}
