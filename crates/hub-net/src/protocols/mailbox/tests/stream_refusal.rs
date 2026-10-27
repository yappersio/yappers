//! Refused streams and caller cancellation preserve other work on the same link.

use super::*;
use crate::{
    AuthenticatedTransportPeer, ScopedControlledRecvStream, ScopedControlledSendStream,
    ScopedLinkClosed, ScopedLinkError, ScopedLinkFuture, ScopedRecvStream, ScopedSendStream,
};
use tokio::sync::Notify;

struct RefuseSecond {
    link: Arc<dyn ScopedLink>,
    accepted: AtomicUsize,
    unexpected: bool,
}
impl ScopedLink for RefuseSecond {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.link.remote()
    }
    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        self.link.export_secret(label, context)
    }
    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.link.open_bi()
    }
    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.link.accept_bi()
    }
    fn accept_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move {
            let (mut send, mut recv) = self.link.accept_bi_controlled().await?;
            if self.accepted.fetch_add(1, Ordering::SeqCst) == 1 {
                send.as_mut()
                    .get_mut()
                    .reset(crate::resources::STREAM_LIMIT_CODE)?;
                recv.as_mut()
                    .get_mut()
                    .stop(crate::resources::STREAM_LIMIT_CODE)?;
                return Err(if self.unexpected {
                    ScopedLinkError::ExporterUnavailable
                } else {
                    ScopedLinkError::StreamRefused
                });
            }
            Ok((send, recv))
        })
    }
    fn close(&self, code: u32, reason: &[u8]) {
        self.link.close(code, reason);
    }
    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.link.closed()
    }
}

#[derive(Debug, Default)]
struct GatedEcho {
    echo: Echo,
    started: AtomicUsize,
    entered: Notify,
    release: Notify,
}
impl MailboxService for GatedEcho {
    type Session = SessionBinding;
    fn session(&self, binding: SessionBinding) -> Self::Session {
        binding
    }
    async fn handle(
        &self,
        session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        if self.started.fetch_add(1, Ordering::SeqCst) == 0 {
            self.entered.notify_one();
            self.release.notified().await;
        }
        self.echo.handle(session, request).await
    }
}

#[tokio::test(start_paused = true)]
async fn stream_limit_refusal_does_not_cancel_an_in_flight_request() {
    let (session, link, _) = pair(8192).await;
    let service = Arc::new(GatedEcho::default());
    let handler = MailboxHandler::new(service.clone());
    let wrapped = Arc::new(RefuseSecond {
        link,
        accepted: AtomicUsize::new(0),
        unexpected: false,
    });
    let serving = tokio::spawn(async move {
        handler.accept_link(endpoint(23), wrapped).await.unwrap();
    });
    let first_session = session.clone();
    let first = tokio::spawn(async move {
        first_session
            .exchange(frame(FrameKind::PENDING, [41; 16], &pending()), 1)
            .await
    });
    service.entered.notified().await;
    let refused = session
        .exchange(frame(FrameKind::PENDING, [42; 16], &pending()), 1)
        .await;
    assert!(matches!(
        refused,
        Err(ClientError::Refused {
            code: hub_core::mailbox_next::error::ErrorCode::RETRY_LATER,
            ..
        })
    ));
    assert!(!first.is_finished());
    assert!(!serving.is_finished());
    service.release.notify_one();
    assert_eq!(
        first.await.unwrap().unwrap().frames()[0].frame.kind,
        FrameKind::PENDING_REPLY
    );
    session
        .exchange(frame(FrameKind::PENDING, [43; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(service.echo.calls.load(Ordering::SeqCst), 2);
    session.0.link.close(0, b"test done");
    serving.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_hedge_releases_its_id_and_preserves_a_healthy_sibling() {
    let (session, link, _) = pair(8192).await;
    let service = Arc::new(GatedEcho::default());
    let handler = MailboxHandler::new(service.clone());
    let serving = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let first_session = session.clone();
    let first = tokio::spawn(async move {
        first_session
            .exchange(frame(FrameKind::PENDING, [44; 16], &pending()), 1)
            .await
    });
    service.entered.notified().await;
    first.abort();
    assert!(matches!(first.await, Err(error) if error.is_cancelled()));
    // Local cancellation releases only the request identity. The same connection
    // continues carrying a second request while the first service call is pending.
    assert!(session.0.active.enter([44; 16]).is_ok());
    session
        .exchange(frame(FrameKind::PENDING, [45; 16], &pending()), 1)
        .await
        .unwrap();
    service.release.notify_one();
    session.0.link.close(0, b"test done");
    serving.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn unexpected_adapter_failure_drains_admitted_work_before_returning_the_error() {
    let (session, link, _) = pair(8192).await;
    let service = Arc::new(GatedEcho::default());
    let handler = MailboxHandler::new(service.clone());
    let wrapped = Arc::new(RefuseSecond {
        link,
        accepted: AtomicUsize::new(0),
        unexpected: true,
    });
    let serving = tokio::spawn(async move { handler.accept_link(endpoint(23), wrapped).await });
    let first_session = session.clone();
    let first = tokio::spawn(async move {
        first_session
            .exchange(frame(FrameKind::PENDING, [53; 16], &pending()), 1)
            .await
    });
    service.entered.notified().await;
    assert!(
        session
            .exchange(frame(FrameKind::PENDING, [54; 16], &pending()), 1)
            .await
            .is_err()
    );
    assert!(!serving.is_finished());
    service.release.notify_one();
    first.await.unwrap().unwrap();
    assert!(matches!(
        serving.await.unwrap(),
        Err(ClientError::Transport(ScopedLinkError::ExporterUnavailable))
    ));
    session.0.link.close(0, b"test done");
}
