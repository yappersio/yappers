//! Socket-free header-only floods preserve another peer's completed Pending exchange.

use super::*;
use hub_core::frame::{FRAME_HEADER_LEN, FrameHeader};
use hub_core::message::MessageType;

async fn pair_as(network: &MemoryNetwork, local_seed: u8) -> (MailboxSession, Arc<dyn ScopedLink>) {
    let local = endpoint(local_seed);
    let remote = endpoint(23);
    let listener = network.listen(IrohEndpointId::from_bytes(remote), hub_core::ALPN_MAILBOX);
    let client = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            crate::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&remote).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    (
        MailboxSession::from_link(local, client, ReceiveBudget::default()).unwrap(),
        server,
    )
}

#[tokio::test(start_paused = true)]
async fn header_only_requests_from_one_source_cannot_starve_another_pending() {
    let network = MemoryNetwork::with_stream_window(128);
    let service = Echo::default();
    let calls = Arc::clone(&service.calls);
    let handler = MailboxHandler::new(service);
    let mut sessions = Vec::new();
    let mut servers = Vec::new();
    let mut held_streams = Vec::new();
    let mut declared = 0;
    // Eight connections with four streams each fit the hosted transport limits.
    // The last header fills the old global reservation exactly, so this attack
    // fails a small healthy request under the previous eager-reservation policy.
    for connection in 0..8 {
        let (session, link) = pair_as(&network, 22).await;
        let handler = handler.clone();
        servers.push(tokio::spawn(async move {
            handler.accept_link(endpoint(23), link).await.unwrap();
        }));
        for stream in 0..4 {
            let (mut send, recv) = session.0.link.open_bi().await.unwrap();
            let length = if connection == 7 && stream == 3 {
                framing::RECEIVE_BYTES - declared - FRAME_HEADER_LEN
            } else {
                1_048_576
            };
            send.write_all(
                &FrameHeader::new(MessageType::MailboxFrame, length)
                    .unwrap()
                    .encode(),
            )
            .await
            .unwrap();
            declared += length + FRAME_HEADER_LEN;
            held_streams.push((send, recv));
        }
        sessions.push(session);
    }
    assert_eq!(declared, framing::RECEIVE_BYTES);
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let (healthy, link) = pair_as(&network, 24).await;
    servers.push(tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    }));
    let began = tokio::time::Instant::now();
    let reply = healthy
        .exchange(frame(FrameKind::PENDING, [99; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(reply.frames()[0].frame.kind, FrameKind::PENDING_REPLY);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(began.elapsed(), std::time::Duration::ZERO);
    // No attack body was supplied and no grace/deadline had to elapse.
    drop(held_streams);
    for session in sessions.iter().chain(std::iter::once(&healthy)) {
        session.0.link.close(0, b"test done");
    }
    for server in servers {
        server.await.unwrap();
    }
}
