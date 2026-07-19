use std::{fmt, sync::Mutex, time::Duration};

use hub_net::{
    EndpointConfig, EndpointMode, HubConnection, HubDialer, HubProtocol, HubProtocolHandler,
    HubRouterBuilder,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::{sync::oneshot, time::timeout};

struct DatagramReceiver {
    received: Mutex<Option<oneshot::Sender<Vec<u8>>>>,
}

impl fmt::Debug for DatagramReceiver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("DatagramReceiver").finish()
    }
}

impl HubProtocolHandler for DatagramReceiver {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let payload = connection
            .read_datagram()
            .await
            .map_err(AcceptError::from)?;
        if let Some(sender) = self.received.lock().expect("receiver lock poisoned").take() {
            let _ = sender.send(payload.to_vec());
        }
        Ok(())
    }
}

#[tokio::test]
async fn bounded_transport_sends_live_datagram_without_waiting() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[91; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (sender, receiver) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            DatagramReceiver {
                received: Mutex::new(Some(sender)),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[92; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();

    assert!(connection.max_datagram_size().is_some_and(|size| size >= 4));
    assert!(connection.datagram_send_buffer_space() > 0);
    assert!(connection.selected_rtt().is_some());
    connection.send_datagram(b"live".to_vec()).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), receiver)
            .await
            .expect("datagram receive timeout")
            .expect("datagram handler exited"),
        b"live"
    );

    connection.close(0_u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.unwrap();
}
