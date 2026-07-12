use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    frame::{FRAME_HEADER_LEN, FrameError, FrameHeader, FrameHeaderV2},
    limits::RECEIPT_BODY_BYTES,
    message::{MessageType, MessageTypeV2},
};
use hub_net::{
    EndpointConfig, EndpointMode, FrameIoError, HubConnection, HubProtocol, HubProtocolHandler,
    HubRouterBuilder, OwnedFrame, OwnedFrameV2, read_frame, read_frame_v2, write_frame,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::{sync::oneshot, time::timeout};

type ReadResults = Vec<Result<OwnedFrame, FrameIoError>>;
type ReadResultV2 = Result<OwnedFrameV2, FrameIoError>;

struct FrameReader {
    sender: Arc<Mutex<Option<oneshot::Sender<ReadResults>>>>,
}

struct FrameReaderV2 {
    sender: Arc<Mutex<Option<oneshot::Sender<ReadResultV2>>>>,
}

impl fmt::Debug for FrameReaderV2 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("FrameReaderV2").finish()
    }
}

impl HubProtocolHandler for FrameReaderV2 {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let result = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::FriendRequest],
            Duration::from_secs(1),
        )
        .await;
        if let Some(sender) = self.sender.lock().expect("reader lock poisoned").take() {
            let _ = sender.send(result);
        }
        Ok(())
    }
}

impl fmt::Debug for FrameReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("FrameReader").finish()
    }
}

impl HubProtocolHandler for FrameReader {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let deadlines = [
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_millis(50),
        ];
        let mut results = Vec::with_capacity(deadlines.len());
        for deadline in deadlines {
            let mut stream = connection
                .accept_bi()
                .await
                .map_err(AcceptError::from_err)?;
            results.push(read_frame(stream.recv_mut(), &[MessageType::Receipt], deadline).await);
        }
        if let Some(sender) = self.sender.lock().expect("reader lock poisoned").take() {
            let _ = sender.send(results);
        }
        Ok(())
    }
}

#[tokio::test]
async fn frame_io_bounds_type_size_and_deadline_before_body_work() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[31; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let (result_sender, result_receiver) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FrameReader {
                sender: Arc::new(Mutex::new(Some(result_sender))),
            },
        )
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let client = EndpointConfig::new(SecretKey::from_bytes(&[32; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let connection = client
        .connect(router.endpoint().addr(), HubProtocol::FriendRequest.alpn())
        .await
        .expect("connect");

    let (mut valid_send, _valid_recv) = connection.open_bi().await.expect("valid stream");
    write_frame(
        &mut valid_send,
        MessageType::Receipt,
        b"receipt-body",
        Duration::from_secs(1),
    )
    .await
    .expect("write valid frame");
    valid_send.finish().expect("finish valid stream");

    let (mut wrong_send, _wrong_recv) = connection.open_bi().await.expect("wrong-type stream");
    wrong_send
        .write_all(&FrameHeader::new(MessageType::Packet, 1).unwrap().encode())
        .await
        .expect("write wrong header");

    let (mut oversized_send, _oversized_recv) =
        connection.open_bi().await.expect("oversized stream");
    let mut oversized_header = FrameHeader::new(MessageType::Receipt, 0).unwrap().encode();
    oversized_header[12..FRAME_HEADER_LEN]
        .copy_from_slice(&((RECEIPT_BODY_BYTES + 1) as u32).to_be_bytes());
    oversized_send
        .write_all(&oversized_header)
        .await
        .expect("write oversized header");

    let (mut idle_send, _idle_recv) = connection.open_bi().await.expect("idle stream");
    idle_send
        .write_all(&[0])
        .await
        .expect("write partial idle header");

    let results = timeout(Duration::from_secs(5), result_receiver)
        .await
        .expect("reader timeout")
        .expect("reader exited");
    assert_eq!(results.len(), 4);
    let valid = results[0].as_ref().expect("valid frame");
    assert_eq!(valid.header().message_type(), MessageType::Receipt);
    assert_eq!(valid.body(), b"receipt-body");
    assert!(matches!(
        results[1],
        Err(FrameIoError::UnexpectedMessageType {
            actual: MessageType::Packet
        })
    ));
    assert!(matches!(
        results[2],
        Err(FrameIoError::Frame(FrameError::BodyTooLarge {
            message_type: MessageType::Receipt,
            actual,
            max: RECEIPT_BODY_BYTES,
        })) if actual == RECEIPT_BODY_BYTES + 1
    ));
    assert!(matches!(results[3], Err(FrameIoError::ReadTimeout)));

    connection.close(0u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.expect("router shutdown");
}

#[tokio::test]
async fn v2_frame_io_reads_exact_registered_type() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[41; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (sender, receiver) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequestV2,
            FrameReaderV2 {
                sender: Arc::new(Mutex::new(Some(sender))),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[42; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = client
        .connect(
            router.endpoint().addr(),
            HubProtocol::FriendRequestV2.alpn(),
        )
        .await
        .unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    let body = b"v2-body";
    send.write_all(
        &FrameHeaderV2::new(MessageTypeV2::FriendRequest, body.len())
            .unwrap()
            .encode(),
    )
    .await
    .unwrap();
    send.write_all(body).await.unwrap();
    send.finish().unwrap();

    let frame = timeout(Duration::from_secs(5), receiver)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(frame.header().message_type(), MessageTypeV2::FriendRequest);
    assert_eq!(frame.body(), body);
    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}
