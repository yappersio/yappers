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
    EndpointConfig, EndpointMode, FriendControlBody, FriendRequestHandler, FriendRequestService,
    FriendRequestServiceError, HubDialer, HubProtocol, HubRouterBuilder,
    HubTransportDiagnosticEvents, HubTransportDiagnosticOutcome, PreparedFriendReceipt,
    ProtocolLimits,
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
