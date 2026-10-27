//! Two-store probes run through real session/framing code on socket-free memory links.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    protocols::mailbox::{ReceiveBudget, framing},
};
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    mailbox_next::{
        ops::{FrameKind, MailboxFrame},
        replies::DescribeReply,
    },
};
use tokio::io::AsyncWriteExt;

async fn connect(
    network: &MemoryNetwork,
    reply: DescribeReply,
    actual: [u8; 32],
    responses: usize,
    delay: Duration,
) -> (MailboxSession, tokio::task::JoinHandle<()>) {
    let local = *iroh::SecretKey::from_bytes(&[98; 32]).public().as_bytes();
    let listener = network.listen(IrohEndpointId::from_bytes(actual), hub_core::ALPN_MAILBOX);
    let task = tokio::spawn(async move {
        let link = listener.accept().await.unwrap();
        for _ in 0..responses {
            let (mut send, mut recv) = link.accept_bi().await.unwrap();
            let frame = framing::read_frame(&mut recv, &ReceiveBudget::default())
                .await
                .unwrap();
            assert_eq!(frame.decoded().frame.kind, FrameKind::DESCRIBE);
            let body: Describe =
                decode_canonical_body(frame.decoded().frame.payload.as_slice()).unwrap();
            assert!(body.signup.is_none());
            framing::require_end(&mut recv).await.unwrap();
            tokio::time::sleep(delay).await;
            let response = MailboxFrame {
                kind: FrameKind::DESCRIBE_REPLY,
                request_id: frame.decoded().frame.request_id,
                payload: BoundedBytes::new(encode_canonical_body(&reply).unwrap()).unwrap(),
                ext: Default::default(),
            };
            framing::write_frame(&mut send, &response).await.unwrap();
            send.shutdown().await.unwrap();
        }
    });
    let link = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&actual).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    (
        MailboxSession::from_link(local, link, ReceiveBudget::default()).unwrap(),
        task,
    )
}

#[tokio::test(start_paused = true)]
async fn two_stores_keep_pin_failures_and_unsupported_protocol_diagnostics_local() {
    let network = MemoryNetwork::with_stream_window(8192);
    let (pin_a, reply_a) = crate::mailbox_probe::tests::fixture_for(73);
    let (pin_b, reply_b) = crate::mailbox_probe::tests::fixture_for(83);
    let endpoint_a = reply_a.descriptor.decode().unwrap().endpoint;
    let endpoint_b = reply_b.descriptor.decode().unwrap().endpoint;
    let (session_a, task_a) = connect(&network, reply_a, endpoint_a, 1, Duration::ZERO).await;
    let (session_b, task_b) = connect(&network, reply_b, endpoint_b, 2, Duration::ZERO).await;
    assert_eq!(
        probe_session(&session_a, pin_a, [1; 16], 2000)
            .await
            .unwrap()
            .pin(),
        pin_a
    );
    assert!(matches!(
        probe_session(&session_b, pin_a, [2; 16], 2000).await,
        Err(ProbeError::Description(_))
    ));
    let refusal = crate::PeerLacksProtocol::new(
        iroh::EndpointId::from_bytes(&endpoint_a).unwrap(),
        hub_core::ALPN_MAILBOX,
        None,
    );
    assert!(
        matches!(exchange_error(pin_a,ClientError::Connect(HubConnectError::PeerLacksProtocol(refusal))),ProbeError::UnsupportedProtocol {store,..} if store==pin_a.store_id())
    );
    assert_eq!(
        probe_session(&session_b, pin_b, [3; 16], 2000)
            .await
            .unwrap()
            .pin(),
        pin_b
    );
    task_a.await.unwrap();
    task_b.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_signed_route_does_not_replace_the_authenticated_transport_identity() {
    let network = MemoryNetwork::new();
    let (pin, reply) = crate::mailbox_probe::tests::fixture();
    let actual = *iroh::SecretKey::from_bytes(&[99; 32]).public().as_bytes();
    let (session, task) = connect(&network, reply, actual, 1, Duration::ZERO).await;
    assert!(matches!(
        probe_session(&session, pin, [4; 16], 2000).await,
        Err(ProbeError::Description(DescriptionError::EndpointMismatch))
    ));
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn descriptor_expiry_includes_time_spent_waiting_for_the_probe_response() {
    let network = MemoryNetwork::new();
    let (pin, reply) = crate::mailbox_probe::tests::fixture();
    let descriptor = reply.descriptor.decode().unwrap();
    let (session, task) = connect(
        &network,
        reply,
        descriptor.endpoint,
        1,
        Duration::from_secs(2),
    )
    .await;
    assert!(matches!(
        probe_session(&session, pin, [5; 16], descriptor.expires_at - 1000).await,
        Err(ProbeError::Description(DescriptionError::Expired))
    ));
    task.await.unwrap();
}
