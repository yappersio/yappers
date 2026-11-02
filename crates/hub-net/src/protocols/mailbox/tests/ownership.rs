//! Payload byte guards survive handler cancellation and completed-result queue handoff.

use super::*;
use std::{fmt, future::pending as pending_forever};
use tokio::sync::{Notify, mpsc};

struct QueueRequest {
    queued: mpsc::Sender<ServiceRequest>,
    ready: Notify,
}
impl fmt::Debug for QueueRequest {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("QueueRequest")
    }
}
impl MailboxService for QueueRequest {
    type Session = ();
    fn session(&self, _binding: SessionBinding) -> Self::Session {}
    async fn handle(
        &self,
        _session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        self.queued
            .send(request)
            .await
            .map_err(|_| ServiceError::Shutdown)?;
        self.ready.notify_one();
        pending_forever().await
    }
}

#[tokio::test(start_paused = true)]
async fn queued_request_keeps_receive_bytes_after_the_handler_is_cancelled() {
    let (session, link, _) = pair(8192).await;
    let (queued, mut retained) = mpsc::channel(1);
    let service = Arc::new(QueueRequest {
        queued,
        ready: Notify::new(),
    });
    let handler = MailboxHandler::new(service.clone());
    let inspection = handler.clone();
    let serving = tokio::spawn(async move { handler.accept_link(endpoint(23), link).await });
    let request = frame(FrameKind::PENDING, [58; 16], &pending());
    let expected = hub_core::codec::encode_wire_frame(&request).unwrap().len();
    let (mut send, _unread) = session.0.link.open_bi().await.unwrap();
    framing::write_frame(&mut send, &request).await.unwrap();
    send.shutdown().await.unwrap();
    service.ready.notified().await;
    assert_eq!(
        inspection.receive_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    serving.abort();
    assert!(matches!(serving.await, Err(error) if error.is_cancelled()));
    // The service-side queue, rather than the cancelled transport future, owns
    // both the raw request allocation and its original admission reservation.
    assert_eq!(
        inspection.receive_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    let request = retained.recv().await.unwrap();
    drop(request);
    assert_eq!(inspection.receive_available_bytes(), framing::RECEIVE_BYTES);
    session.0.link.close(0, b"test done");
}

struct QueueResponse {
    queued: mpsc::Sender<ServiceResponse>,
    ready: Notify,
}
impl fmt::Debug for QueueResponse {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("QueueResponse")
    }
}
impl MailboxService for QueueResponse {
    type Session = ();
    fn session(&self, _binding: SessionBinding) -> Self::Session {}
    async fn handle(
        &self,
        _session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (request, _, resources) = request.into_parts();
        let (receive, response) = resources.into_parts();
        let frames = vec![frame(
            FrameKind::PENDING_REPLY,
            request.request_id,
            &pending_reply(),
        )];
        drop(request);
        drop(receive);
        let prepared = response.prepare(frames)?;
        self.queued
            .send(prepared)
            .await
            .map_err(|_| ServiceError::Shutdown)?;
        self.ready.notify_one();
        pending_forever().await
    }
}

#[tokio::test(start_paused = true)]
async fn unpolled_completed_response_stays_charged_after_handler_cancellation() {
    let (session, link, _) = pair(8192).await;
    let (queued, mut retained) = mpsc::channel(1);
    let service = Arc::new(QueueResponse {
        queued,
        ready: Notify::new(),
    });
    let handler = MailboxHandler::new(service.clone());
    let inspection = handler.clone();
    let serving = tokio::spawn(async move { handler.accept_link(endpoint(23), link).await });
    let expected = hub_core::codec::encode_wire_frame(&frame(
        FrameKind::PENDING_REPLY,
        [59; 16],
        &pending_reply(),
    ))
    .unwrap()
    .len();
    let (mut send, _unread) = session.0.link.open_bi().await.unwrap();
    framing::write_frame(&mut send, &frame(FrameKind::PENDING, [59; 16], &pending()))
        .await
        .unwrap();
    send.shutdown().await.unwrap();
    service.ready.notified().await;
    assert_eq!(inspection.receive_available_bytes(), framing::RECEIVE_BYTES);
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    serving.abort();
    assert!(matches!(serving.await, Err(error) if error.is_cancelled()));
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    let prepared = retained.recv().await.unwrap();
    assert_eq!(prepared.encoded_bytes(), expected);
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    drop(prepared);
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES
    );
    session.0.link.close(0, b"test done");
}
