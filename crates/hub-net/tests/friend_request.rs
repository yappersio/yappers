use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{frame::FrameHeaderV2, message::MessageTypeV2};
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBody, FriendRequestHandler, FriendRequestService,
    FriendRequestServiceError, HubDialer, HubProtocol, HubRouterBuilder,
};
use iroh::SecretKey;

#[derive(Debug)]
struct RejectProbe {
    called: Arc<AtomicBool>,
}

impl FriendRequestService for RejectProbe {
    async fn handle(
        &self,
        _peer: hub_net::AuthenticatedTransportPeer,
        _body: FriendControlBody,
    ) -> Result<hub_core::friend::ReceiptBody, FriendRequestServiceError> {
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
        .write_all(
            &FrameHeaderV2::new(MessageTypeV2::Packet, 0)
                .unwrap()
                .encode(),
        )
        .await
        .unwrap();
    stream.send_mut().finish().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}
