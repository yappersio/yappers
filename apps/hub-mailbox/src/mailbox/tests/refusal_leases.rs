//! Refused untrusted namespace hints do not pin a victim behind unread error replies.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use hub_core::{
    ids::IrohEndpointId,
    mailbox::{
        error::{ErrorCode, ErrorReply},
        inbox::Pending,
    },
};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    protocols::mailbox::{MailboxHandler, ReceiveBudget, framing},
};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn bad_proofs_with_blocked_replies_release_every_operation_counter() {
    let f = Fixture::new(35).await;
    let other_grant = allocation_binding::grant_id(f.roster.allocation, &[78; 32]).unwrap();
    let mut other = f
        .grants()
        .grants
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    let mut policy: Grant = decode_canonical_body(other.payload.as_slice()).unwrap();
    policy.id = other_grant;
    other.id = other_grant;
    other.ext = AllocationBindingExtensions::new([78; 32]);
    other.payload = BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap();
    let _: GrantBatchReply = call(
        &f.session,
        FrameKind::GRANT_BATCH,
        75,
        &GrantBatch {
            grants: BoundedVec::new(vec![CanonicalBytes::from_value(&other).unwrap()]).unwrap(),
            ext: Default::default(),
        },
    )
    .await;

    // Each unread refusal keeps only its exact response bytes charged. Work,
    // source, allocation and grant counters are already free.
    let network = MemoryNetwork::with_stream_window(1);
    let endpoint = f
        .service
        .shared
        .store()
        .unwrap()
        .config()
        .endpoint_key
        .into_bytes();
    let listener = network.listen(IrohEndpointId::from_bytes(endpoint), hub_core::ALPN_MAILBOX);
    let handler = MailboxHandler::new(Arc::clone(&f.service));
    let server = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                next = listener.accept() => match next {
                    Ok(link) => { let handler = handler.clone(); tasks.spawn(async move {
                        let _ = handler.accept_link(endpoint, link).await;
                    }); },
                    Err(_) => break,
                },
                _ = tasks.join_next(), if !tasks.is_empty() => {},
            }
        }
    });
    let local = *iroh::SecretKey::from_bytes(&[97; 32]).public().as_bytes();
    let mut held = Vec::new();
    for id in 76..80 {
        let link = network
            .dialer(IrohEndpointId::from_bytes(local))
            .dial(
                hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&endpoint).unwrap()),
                hub_core::ALPN_MAILBOX,
            )
            .await
            .unwrap();
        let mut put = f.put(id);
        if id == 77 {
            let mut copy = put.copy.decode().unwrap();
            let mut header = copy.header.decode().unwrap();
            header.grant_id = other_grant;
            copy.header = CanonicalBytes::from_value(&header).unwrap();
            put.copy = CanonicalBytes::from_value(&copy).unwrap();
        }
        put.signature = zero();
        let (mut send, mut receive) = link.open_bi().await.unwrap();
        framing::write_frame(
            &mut send,
            &MailboxFrame {
                kind: FrameKind::PUT,
                request_id: [id; 16],
                payload: BoundedBytes::new(encode_canonical_body(&put).unwrap()).unwrap(),
                ext: Default::default(),
            },
        )
        .await
        .unwrap();
        send.shutdown().await.unwrap();
        let mut started = [0; 1];
        receive.read_exact(&mut started).await.unwrap();
        held.push((link, receive));
    }
    let victim = raw(
        &f.session,
        FrameKind::PENDING,
        80,
        &Pending {
            after_seq: 0,
            limit: 1,
            ext: Default::default(),
        },
    )
    .await;
    let link = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&endpoint).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let (mut send, mut receive) = link.open_bi().await.unwrap();
    let mut fifth = f.put(81);
    fifth.signature = zero();
    framing::write_frame(
        &mut send,
        &MailboxFrame {
            kind: FrameKind::PUT,
            request_id: [81; 16],
            payload: BoundedBytes::new(encode_canonical_body(&fifth).unwrap()).unwrap(),
            ext: Default::default(),
        },
    )
    .await
    .unwrap();
    send.shutdown().await.unwrap();
    let fifth = framing::read_frame(&mut receive, &ReceiveBudget::default())
        .await
        .unwrap();
    let refused: ErrorReply =
        decode_canonical_body(fifth.decoded().frame.payload.as_slice()).unwrap();
    drop(held);
    link.close(0, b"test complete");
    server.abort();
    let _ = server.await;
    f.close().await;
    assert_eq!(
        victim.kind,
        FrameKind::PENDING_REPLY,
        "unverified claims pinned the victim allocation"
    );
    assert_eq!(
        refused.code,
        ErrorCode::ADMISSION_DENIED,
        "unread refusals retained source operation capacity"
    );
}
