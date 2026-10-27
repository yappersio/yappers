//! Header-only and incremental-body attacks cannot monopolize shared receive memory.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{receive_budget::BudgetSource, *};
use hub_core::{bounded::BoundedBytes, mailbox_next::inbox::Pending};
use std::{
    future::{Future, poll_fn},
    net::{IpAddr, Ipv4Addr},
    pin::Pin,
    task::Poll,
};
use tokio::io::{DuplexStream, duplex};

type HeldRead = Pin<Box<dyn Future<Output = Result<ReceivedFrame, ClientError>> + Send>>;

async fn header_only(budget: ReceiveBudget, length: usize) -> (DuplexStream, HeldRead) {
    let (mut send, mut recv) = duplex(2 * RECEIVE_CHUNK_BYTES);
    send.write_all(
        &FrameHeader::new(MessageType::MailboxFrame, length)
            .unwrap()
            .encode(),
    )
    .await
    .unwrap();
    let reading: HeldRead = Box::pin(async move { read_frame(&mut recv, &budget).await });
    (send, reading)
}

async fn poll_once(reading: &mut HeldRead) -> Poll<Result<ReceivedFrame, ClientError>> {
    poll_fn(|cx| Poll::Ready(reading.as_mut().poll(cx))).await
}

async fn pending_is_admitted(budget: &ReceiveBudget) {
    let frame = MailboxFrame {
        kind: hub_core::mailbox_next::ops::FrameKind::PENDING,
        request_id: [91; 16],
        payload: BoundedBytes::new(
            encode_canonical_body(&Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            })
            .unwrap(),
        )
        .unwrap(),
        ext: Default::default(),
    };
    let (mut send, mut recv) = duplex(1024);
    write_frame(&mut send, &frame).await.unwrap();
    let received = read_frame(&mut recv, budget).await.unwrap();
    assert!(received.decoded().frame == frame);
}

#[tokio::test(start_paused = true)]
async fn one_connections_maximum_headers_leave_shared_memory_for_another_pending() {
    let shared = ReceiveBudget::default();
    let attacker = shared.for_source(BudgetSource::Endpoint([1; 32])).unwrap();
    let healthy = shared.for_source(BudgetSource::Endpoint([2; 32])).unwrap();
    let mut held = Vec::new();
    let mut refused = 0;
    for _ in 0..32 {
        let (send, mut reading) = header_only(attacker.clone(), 1_048_576).await;
        let result = poll_once(&mut reading).await;
        if result.is_pending() {
            held.push((send, reading));
        } else {
            assert!(matches!(result, Poll::Ready(Err(ClientError::Capacity))));
            refused += 1;
        }
    }
    assert!(!held.is_empty());
    assert!(refused > 0);
    let charged = RECEIVE_BYTES - shared.available_bytes();
    assert_eq!(
        charged,
        held.len() * (RECEIVE_CHUNK_BYTES + FRAME_HEADER_LEN)
    );
    assert!(charged <= CONNECTION_RECEIVE_BYTES);
    pending_is_admitted(&healthy).await;
    drop(held);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn many_connections_from_one_direct_source_keep_other_sources_admissible() {
    let shared = ReceiveBudget::default();
    let source = BudgetSource::Direct(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
    let healthy = shared
        .for_source(BudgetSource::Direct(IpAddr::V4(Ipv4Addr::new(
            192, 0, 2, 2,
        ))))
        .unwrap();
    let mut held = Vec::new();
    let mut refused = 0;
    for _ in 0..8 {
        let connection = shared.for_source(source).unwrap();
        for _ in 0..32 {
            let (send, mut reading) = header_only(connection.clone(), 1_048_576).await;
            let result = poll_once(&mut reading).await;
            if result.is_pending() {
                held.push((send, reading));
            } else {
                assert!(matches!(result, Poll::Ready(Err(ClientError::Capacity))));
                refused += 1;
            }
        }
    }
    let charged = RECEIVE_BYTES - shared.available_bytes();
    assert!(charged > CONNECTION_RECEIVE_BYTES);
    assert!(charged <= SOURCE_RECEIVE_BYTES);
    assert!(refused > 0);
    pending_is_admitted(&healthy).await;
    drop(held);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn receive_reservations_grow_with_arrivals_and_abort_releases_every_chunk() {
    let shared = ReceiveBudget::default();
    let connection = shared.for_source(BudgetSource::Endpoint([3; 32])).unwrap();
    let (mut send, mut reading) = header_only(connection, 1_048_576).await;
    assert!(poll_once(&mut reading).await.is_pending());
    let initial = RECEIVE_BYTES - shared.available_bytes();
    assert_eq!(initial, RECEIVE_CHUNK_BYTES + FRAME_HEADER_LEN);
    for chunks_received in 1..=3 {
        send.write_all(&vec![0; RECEIVE_CHUNK_BYTES]).await.unwrap();
        assert!(poll_once(&mut reading).await.is_pending());
        let charged = RECEIVE_BYTES - shared.available_bytes();
        let arrived = chunks_received * RECEIVE_CHUNK_BYTES + FRAME_HEADER_LEN;
        assert!(charged >= arrived);
        assert!(charged <= arrived + RECEIVE_CHUNK_BYTES);
        assert!(charged > initial);
    }
    drop(reading);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
    pending_is_admitted(&shared.for_source(BudgetSource::Endpoint([3; 32])).unwrap()).await;
}
