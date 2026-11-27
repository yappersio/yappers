use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    frame::FrameHeader, message::MessageType, sender_authority::FinalizedArtifactAuthorityEvidence,
};
use hub_net::{
    ConnectionPurpose, EndpointConfig, EndpointMode, FriendControlBody, FriendRequestHandler,
    FriendRequestService, FriendRequestServiceError, HubDialer, HubProtocol, HubRouterBuilder,
    HubTransportDiagnosticEvents, HubTransportDiagnosticOutcome, PreparedFriendReceipt,
    ProtocolLimits, endpoint_purpose,
};
use iroh::SecretKey;

#[derive(Debug)]
struct RejectProbe {
    called: Arc<AtomicBool>,
}

impl FriendRequestService for RejectProbe {
    async fn stage_request(
        &self,
        _peer: hub_net::AuthenticatedTransportPeer,
        _body: hub_core::friend::FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        self.called.store(true, Ordering::SeqCst);
        Err(FriendRequestServiceError::Rejected("unexpected live stage"))
    }
    async fn handle(
        &self,
        _peer: hub_net::AuthenticatedTransportPeer,
        _body: FriendControlBody,
        _authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        self.called.store(true, Ordering::SeqCst);
        Err(FriendRequestServiceError::Rejected("unexpected call"))
    }
}

#[tokio::test]
async fn friend_request_rejects_packet_kind_before_application() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[51; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RejectProbe {
                called: Arc::clone(&called),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[52; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    stream
        .send_mut()
        .write_all(&FrameHeader::new(MessageType::Packet, 0).unwrap().encode())
        .await
        .unwrap();
    stream.send_mut().finish().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn friend_request_reports_invalid_canonical_body_before_application() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[61; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let diagnostics = HubTransportDiagnosticEvents::channel();
    let mut diagnostic_receiver = diagnostics.subscribe();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RejectProbe {
                called: Arc::clone(&called),
            })
            .with_diagnostics(diagnostics),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[62; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    stream
        .send_mut()
        .write_all(
            &FrameHeader::new(MessageType::FriendRequest, 1)
                .unwrap()
                .encode(),
        )
        .await
        .unwrap();
    stream.send_mut().write_all(&[0xff]).await.unwrap();
    stream.send_mut().finish().unwrap();

    let event = tokio::time::timeout(Duration::from_secs(2), diagnostic_receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.protocol, HubProtocol::FriendRequest);
    assert_eq!(event.outcome, HubTransportDiagnosticOutcome::Malformed);
    assert_eq!(event.byte_count, 1);
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn friend_request_reports_peer_that_never_opens_stream() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let diagnostics = HubTransportDiagnosticEvents::channel();
    let mut diagnostic_receiver = diagnostics.subscribe();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RejectProbe {
                called: Arc::new(AtomicBool::new(false)),
            })
            .with_diagnostics(diagnostics),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();

    let observation_timeout = ProtocolLimits::for_protocol(HubProtocol::FriendRequest)
        .frame_read_timeout
        + Duration::from_secs(5);
    let event = tokio::time::timeout(observation_timeout, diagnostic_receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.protocol, HubProtocol::FriendRequest);
    assert_eq!(event.outcome, HubTransportDiagnosticOutcome::TimedOut);
    assert_eq!(event.byte_count, 0);

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[path = "../../hub-core/tests/support/mailbox_request.rs"]
mod mailbox_request;

use std::sync::atomic::AtomicUsize;

use hub_core::{codec::CanonicalBytes, friend::FriendRequestBody, ids::AccountId};
use hub_net::{HubConnection, HubProtocolHandler, ProtocolAcceptError, write_wire_body};
use tokio::sync::Notify;

fn request_body() -> FriendRequestBody {
    FriendRequestBody {
        ext: Default::default(),
        request: CanonicalBytes::from_value(&mailbox_request::request(
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            hub_core::ids::ManifestId::from_bytes([3; 32]),
        ))
        .unwrap(),
    }
}

#[derive(Debug)]
struct AcceptProbe {
    accepted: Arc<AtomicUsize>,
}

impl FriendRequestService for AcceptProbe {
    async fn stage_request(
        &self,
        _peer: hub_net::AuthenticatedTransportPeer,
        _body: FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        self.accepted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn handle(
        &self,
        _peer: hub_net::AuthenticatedTransportPeer,
        _body: FriendControlBody,
        _authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        Err(FriendRequestServiceError::Rejected(
            "unexpected live decision",
        ))
    }
}

#[derive(Debug)]
struct ObservedFriendRequestHandler {
    inner: FriendRequestHandler<AcceptProbe>,
    finished: Arc<Notify>,
}

impl HubProtocolHandler for ObservedFriendRequestHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let result = self.inner.accept(connection).await;
        self.finished.notify_one();
        result
    }
}

async fn exchange_request_on(connection: &HubConnection, body: &FriendRequestBody) {
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(stream.send_mut(), body, limits.frame_write_timeout)
        .await
        .unwrap();
    stream.finish_request().unwrap();
    stream
        .require_response_end(limits.frame_read_timeout)
        .await
        .unwrap();
}

#[tokio::test]
async fn two_exchanges_on_one_connection_both_complete() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[81; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            ObservedFriendRequestHandler {
                inner: FriendRequestHandler::new(AcceptProbe {
                    accepted: Arc::clone(&accepted),
                }),
                finished: Arc::new(Notify::new()),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[82; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    assert_eq!(
        endpoint_purpose(client.id()),
        Some(ConnectionPurpose::friend_request()),
        "the friend-request handler tags its authenticated peer"
    );
    let body = request_body();
    exchange_request_on(&connection, &body).await;
    exchange_request_on(&connection, &body).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 2);

    connection.close(0u8.into(), b"two exchanges complete");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_handler_ends_when_the_client_closes() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[83; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let finished = Arc::new(Notify::new());
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            ObservedFriendRequestHandler {
                inner: FriendRequestHandler::new(AcceptProbe {
                    accepted: Arc::new(AtomicUsize::new(0)),
                }),
                finished: Arc::clone(&finished),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[84; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    exchange_request_on(&connection, &request_body()).await;
    connection.close(0u8.into(), b"client closed");
    tokio::time::timeout(Duration::from_secs(5), finished.notified())
        .await
        .unwrap();

    client.close().await;
    router.shutdown().await.unwrap();
}
