//! Concurrent bounded stream handler; opaque requests never reach the service.

mod budget;
mod response;
mod service;
pub use service::{
    MailboxService, RequestReceiveGuard, RequestResources, ResponseContext, ServiceRequest,
    ServiceResponse,
};

use budget::{ConnectionBudget, ResponseBudget};

use super::{
    ClientError, ReceiveBudget, ServiceError, SessionBinding, binding::ActiveRequests, framing,
};
use crate::protocols::hub_link::HubLink;
use crate::{
    HubConnection, HubProtocolHandler, ScopedControlledRecvStream, ScopedControlledSendStream,
    ScopedLink,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::{ErrorCode, ErrorReply},
        frame_decode::PayloadStatus,
        inbox::Get,
        ops::{FrameKind, MailboxFrame},
    },
};
mod established;
use established::Established;
use n0_future::{FuturesUnordered, StreamExt};
use std::{fmt, future::Future, sync::Arc};
use tokio::time::{Instant, timeout, timeout_at};

/// Handler for the mailbox ALPN using shared Hub resource admission.
pub struct MailboxHandler<S> {
    service: Arc<S>,
    receive: ReceiveBudget,
    response: ResponseBudget,
    established: Established,
    signed_in: Established,
    authenticated: Option<super::AuthenticatedEndpoints>,
}

impl<S: MailboxService> fmt::Debug for MailboxHandler<S> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_struct("MailboxHandler")
            .finish_non_exhaustive()
    }
}
impl<S: MailboxService> Clone for MailboxHandler<S> {
    fn clone(&self) -> Self {
        Self {
            service: Arc::clone(&self.service),
            receive: self.receive.clone(),
            response: self.response.clone(),
            established: self.established.clone(),
            signed_in: self.signed_in.clone(),
            authenticated: self.authenticated.clone(),
        }
    }
}
impl<S: MailboxService> MailboxHandler<S> {
    /// Shares one 32 MiB receive allowance across this handler's accepted connections.
    pub fn new(service: S) -> Self {
        Self {
            service: Arc::new(service),
            receive: ReceiveBudget::default(),
            response: ResponseBudget::default(),
            established: Established::default(),
            signed_in: Established::signed_in(),
            authenticated: None,
        }
    }
    /// MB-7: names every endpoint that authenticates an allocation here in `known` (the
    /// router's known peers), so its later connections use the established lane, or the
    /// signed-in one while the allocation is too young for it.
    #[must_use]
    pub fn with_known_peers(mut self, known: crate::KnownPeerEndpoints) -> Self {
        self.established = self.established.with_known(known.clone());
        self.signed_in = self.signed_in.with_known(known);
        self
    }
    /// Names every endpoint that authenticates a session here in `authenticated`, whatever
    /// its allocation's standing (a service beside the mailbox serves those endpoints).
    #[must_use]
    pub fn with_authenticated_endpoints(
        mut self,
        authenticated: super::AuthenticatedEndpoints,
    ) -> Self {
        self.authenticated = Some(authenticated);
        self
    }
    #[cfg(test)]
    pub(super) fn receive_available_bytes(&self) -> usize {
        self.receive.available_bytes()
    }
    #[cfg(test)]
    pub(super) fn response_available_bytes(&self) -> usize {
        self.response.available_bytes()
    }
    /// Runs the identical protocol over an authenticated in-memory transport seam.
    /// No endpoint is created and no route or relay policy is bypassed.
    pub async fn accept_link(
        &self,
        store_endpoint: [u8; 32],
        link: Arc<dyn ScopedLink>,
    ) -> Result<(), ClientError> {
        let binding = SessionBinding::for_server(store_endpoint, link.as_ref())?;
        let remote = *binding.remote_endpoint();
        // An established allocation's endpoint (checked against the store again now) uses
        // the reserves no stranger touches, up to its allocation's connection cap.
        let admission = self
            .established
            .admit(remote, |account| self.service.is_established(account));
        // A signed-in allocation that is not established: the ordinary reserves, but no more
        // than its few connections.
        let signed_in = match &admission {
            established::Admission::Ordinary => self.signed_in.admit(remote, |_| true),
            _ => established::Admission::Ordinary,
        };
        let _signed_in = match signed_in {
            established::Admission::Full => {
                link.close(0, b"mailbox account connections full");
                return Ok(());
            }
            established::Admission::Established(guard) => Some(guard),
            established::Admission::Ordinary => None,
        };
        let (receive, response, _guard) = match admission {
            established::Admission::Full => {
                link.close(0, b"mailbox established connections full");
                return Ok(());
            }
            established::Admission::Established(guard) => {
                let service = Arc::clone(&self.service);
                let account = guard.account;
                let standing = framing::StandingCheck::new(move || service.is_established(account));
                (
                    self.receive
                        .for_connection(&binding)?
                        .for_established(account, standing.clone())?,
                    self.response
                        .established_connection(&binding, account, standing),
                    Some(guard),
                )
            }
            established::Admission::Ordinary => (
                self.receive.for_connection(&binding)?,
                self.response.connection(&binding),
                None,
            ),
        };
        let noted = std::sync::atomic::AtomicBool::new(false);
        let unproven_until = Instant::now() + super::policy::UNPROVEN_LIFETIME;
        let session = self.service.session(binding);
        let active = ActiveRequests::default();
        let mut streams = FuturesUnordered::new();
        loop {
            // A connection past its unproven time finishes what it asked and takes no more.
            let expired = !noted.load(std::sync::atomic::Ordering::Acquire)
                && Instant::now() >= unproven_until;
            if streams.len() >= super::policy::ACCEPTED_STREAMS || expired && !streams.is_empty() {
                streams.next().await;
                continue;
            }
            if streams.is_empty() {
                // A signup solves its work on this connection without a word.
                let until = if noted.load(std::sync::atomic::Ordering::Acquire) {
                    Instant::now() + super::policy::IDLE_TIMEOUT
                } else {
                    unproven_until
                };
                let stream = match timeout_at(until, link.accept_bi_controlled()).await {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(crate::ScopedLinkError::StreamRefused)) => continue,
                    Ok(Err(error)) => return finish_accept_error(error, &mut streams).await,
                    Err(_) => {
                        link.close(0, b"mailbox idle");
                        return Ok(());
                    }
                };
                streams.push(self.serve(
                    &session,
                    &active,
                    &receive,
                    &response,
                    stream,
                    (remote, &noted),
                ));
            } else {
                tokio::select! {
                    next = link.accept_bi_controlled() => match next {
                        Ok(stream) => streams.push(self.serve(&session, &active, &receive, &response, stream, (remote, &noted))),
                        Err(crate::ScopedLinkError::StreamRefused) => continue,
                        Err(error) => return finish_accept_error(error, &mut streams).await,
                    },
                    _ = streams.next() => {},
                }
            }
        }
    }

    async fn serve(
        &self,
        session: &S::Session,
        active: &ActiveRequests,
        receive: &ReceiveBudget,
        response_budget: &ConnectionBudget,
        (mut send, mut recv): (ScopedControlledSendStream, ScopedControlledRecvStream),
        (remote, noted): ([u8; 32], &std::sync::atomic::AtomicBool),
    ) -> Result<(), ClientError> {
        let result = self
            .serve_inner(
                session,
                active,
                receive,
                response_budget,
                &mut send,
                &mut recv,
            )
            .await;
        // Once per connection, after it authenticated: named as authenticated, and as
        // established only while the store counts the allocation so.
        if !noted.load(std::sync::atomic::Ordering::Acquire)
            && let Some(account) = self.service.response_account(session)
        {
            noted.store(true, std::sync::atomic::Ordering::Release);
            if let Some(authenticated) = &self.authenticated {
                authenticated.note(
                    remote,
                    super::Authenticated {
                        account,
                        established: self.service.is_established(account),
                    },
                );
            }
            if self.service.is_established(account) {
                self.established.note(account, remote, |candidate| {
                    self.service.is_established(candidate)
                });
            } else {
                self.signed_in.note(account, remote, |_| true);
            }
        }
        if matches!(result, Err(ClientError::Capacity)) {
            let _ = send.as_mut().get_mut().reset(super::BACKPRESSURE_CODE);
            let _ = recv.as_mut().get_mut().stop(super::BACKPRESSURE_CODE);
        }
        result
    }

    async fn serve_inner(
        &self,
        session: &S::Session,
        active: &ActiveRequests,
        receive: &ReceiveBudget,
        response_budget: &ConnectionBudget,
        send: &mut ScopedControlledSendStream,
        recv: &mut ScopedControlledRecvStream,
    ) -> Result<(), ClientError> {
        let deadline = Instant::now() + framing::FRAME_DEADLINE;
        let account = self.service.response_account(session);
        let received = framing::read_frame(recv, receive).await?;
        let received_wire_bytes = received.received_bytes();
        let (decoded, receive_permit) = received.into_parts();
        let id = decoded.frame.request_id;
        let kind = decoded.frame.kind;
        if kind.code() & 0x80 != 0 {
            drop(decoded);
            drop(receive_permit);
            return Err(ClientError::UnexpectedReply);
        }
        let _active = match active.enter(id) {
            Ok(guard) => guard,
            Err(error) => {
                drop(decoded);
                drop(receive_permit);
                let context = ResponseContext::new(
                    id,
                    kind,
                    Vec::new(),
                    framing::REPLY_OVERHEAD_BYTES,
                    response_budget,
                    account,
                );
                let response = context
                    .clone()
                    .prepare(vec![error_frame(id, ErrorCode::MALFORMED)?])
                    .map_err(response_error)?;
                timeout(framing::FRAME_DEADLINE, response.write(send, &context))
                    .await
                    .map_err(|_| ClientError::Timeout)??;
                return Err(error);
            }
        };
        timeout_at(deadline, framing::require_end(recv))
            .await
            .map_err(|_| ClientError::Timeout)??;
        let maximum = super::session::response_limit(&decoded.frame)?;
        let get_ids = if kind == FrameKind::GET && matches!(decoded.payload, PayloadStatus::Known) {
            decode_canonical_body::<Get>(decoded.frame.payload.as_slice())?
                .ids
                .into_inner()
        } else {
            Vec::new()
        };
        let context = ResponseContext::new(id, kind, get_ids, maximum, response_budget, account);
        let response = match decoded.payload {
            PayloadStatus::Unknown { .. } => {
                let reply = decoded
                    .unsupported_reply()?
                    .ok_or(ClientError::UnexpectedReply)?;
                drop(decoded.frame);
                drop(receive_permit);
                context
                    .clone()
                    .prepare(vec![reply])
                    .map_err(response_error)?
            }
            PayloadStatus::Malformed(_) => {
                drop(decoded.frame);
                drop(receive_permit);
                context
                    .clone()
                    .prepare(vec![error_frame(id, ErrorCode::MALFORMED)?])
                    .map_err(response_error)?
            }
            PayloadStatus::Known => match self
                .service
                .handle(
                    session,
                    ServiceRequest::new(
                        decoded.frame,
                        received_wire_bytes,
                        receive_permit,
                        context.clone(),
                    ),
                )
                .await
            {
                Ok(reply) => reply,
                Err(ServiceError::Capacity) => return Err(ClientError::Capacity),
                Err(ServiceError::Shutdown) => context
                    .clone()
                    .prepare(vec![error_frame(id, ErrorCode::RETRY_LATER)?])
                    .map_err(response_error)?,
                Err(ServiceError::InvalidResponse) => context
                    .clone()
                    .prepare(vec![error_frame(id, ErrorCode::INTEGRITY_FAILURE)?])
                    .map_err(response_error)?,
            },
        };
        timeout_at(
            Instant::now() + super::policy::RESPONSE_TIMEOUT,
            response.write(send, &context),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        Ok(())
    }
}
impl<S: MailboxService> HubProtocolHandler for MailboxHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        crate::connection_observer::tag_unverified_endpoint_purpose(
            connection.remote_id(),
            crate::connection_observer::ConnectionPurpose::mailbox(),
        );
        let local = *connection.local_id().as_bytes();
        self.accept_link(local, Arc::new(HubLink(Arc::new(connection))))
            .await
            .map_err(iroh::protocol::AcceptError::from_err)
    }
}

fn error_frame(request_id: [u8; 16], code: ErrorCode) -> Result<MailboxFrame, ClientError> {
    let error = ErrorReply {
        code,
        retry_after_ms: 0,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: Default::default(),
    };
    Ok(MailboxFrame {
        kind: FrameKind::ERROR,
        request_id,
        payload: BoundedBytes::new(encode_canonical_body(&error)?)
            .map_err(|_| ClientError::Capacity)?,
        ext: Default::default(),
    })
}

// Resource refusal is handled by the caller. A lost connection cannot deliver
// outstanding replies; an unexpected adapter failure must give healthy admitted
// work its existing response window before ending the handler with that failure.
async fn finish_accept_error<F: Future>(
    error: crate::ScopedLinkError,
    streams: &mut FuturesUnordered<F>,
) -> Result<(), ClientError> {
    if matches!(
        error,
        crate::ScopedLinkError::Closed { .. }
            | crate::ScopedLinkError::Connection(_)
            | crate::ScopedLinkError::Partitioned
    ) {
        return Ok(());
    }
    let _ = timeout(super::policy::RESPONSE_TIMEOUT, async {
        while streams.next().await.is_some() {}
    })
    .await;
    Err(error.into())
}

fn response_error(error: ServiceError) -> ClientError {
    match error {
        ServiceError::Capacity => ClientError::Capacity,
        _ => ClientError::UnexpectedReply,
    }
}
