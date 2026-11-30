//! Header-only and incremental-body attacks cannot monopolize shared receive memory.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    receive_budget::{BudgetSource, SMALL_FRAME_RESERVE_BYTES, SOURCE_INCOMPLETE_FRAMES},
    *,
};
use hub_core::{bounded::BoundedBytes, mailbox::inbox::Pending};
use std::{
    future::{Future, poll_fn},
    net::{IpAddr, Ipv4Addr},
    pin::Pin,
    task::Poll,
};
use tokio::io::{DuplexStream, duplex};

type HeldRead = Pin<Box<dyn Future<Output = Result<ReceivedFrame, ClientError>> + Send>>;
const CHUNK: usize = 64 * 1024;

async fn header_only(budget: ReceiveBudget, length: usize) -> (DuplexStream, HeldRead) {
    let (mut send, mut recv) = duplex(2 * CHUNK);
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
        kind: hub_core::mailbox::ops::FrameKind::PENDING,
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
    assert_eq!((held.len(), refused), (32, 0));
    let charged = RECEIVE_BYTES - shared.available_bytes();
    assert_eq!(charged, held.len() * FRAME_HEADER_LEN);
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
    assert_eq!(
        charged,
        held.len().min(SOURCE_INCOMPLETE_FRAMES) * FRAME_HEADER_LEN
    );
    assert!(charged <= SOURCE_RECEIVE_BYTES);
    assert!(refused > 0);
    pending_is_admitted(&healthy).await;
    drop(held);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn receive_reservations_grow_with_arrivals_and_abort_releases_every_byte() {
    let shared = ReceiveBudget::default();
    let connection = shared.for_source(BudgetSource::Endpoint([3; 32])).unwrap();
    let (mut send, mut reading) = header_only(connection, 1_048_576).await;
    assert!(poll_once(&mut reading).await.is_pending());
    let initial = RECEIVE_BYTES - shared.available_bytes();
    assert_eq!(initial, FRAME_HEADER_LEN);
    let mut arrived = 0;
    for _ in 0..4 {
        send.write_all(&vec![0; CHUNK]).await.unwrap();
        arrived += CHUNK;
        loop {
            assert!(poll_once(&mut reading).await.is_pending());
            let charged = RECEIVE_BYTES - shared.available_bytes();
            assert!(charged > initial);
            assert!(charged <= FRAME_HEADER_LEN + arrived);
            if charged == FRAME_HEADER_LEN + arrived {
                break;
            }
        }
    }
    drop(reading);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
    pending_is_admitted(&shared.for_source(BudgetSource::Endpoint([3; 32])).unwrap()).await;
}

#[tokio::test(start_paused = true)]
async fn four_header_only_sources_leave_the_global_budget_for_a_healthy_pending() {
    let shared = ReceiveBudget::default();
    let healthy = shared.for_source(BudgetSource::Endpoint([99; 32])).unwrap();
    let mut held = Vec::new();
    for seed in 1..=4 {
        let source = shared
            .for_source(BudgetSource::Endpoint([seed; 32]))
            .unwrap();
        for _ in 0..256 {
            let (send, mut reading) = header_only(source.clone(), 1_048_576).await;
            let result = poll_once(&mut reading).await;
            if result.is_pending() {
                held.push((send, reading));
            } else {
                assert!(matches!(result, Poll::Ready(Err(ClientError::Capacity))));
            }
        }
    }
    let charged = RECEIVE_BYTES - shared.available_bytes();
    assert_eq!(
        charged,
        held.len().min(4 * SOURCE_INCOMPLETE_FRAMES) * FRAME_HEADER_LEN
    );
    assert!(held.len() > 4 * SOURCE_INCOMPLETE_FRAMES / 2);
    pending_is_admitted(&healthy).await;
    drop(held);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
}

/// MB-5: stalled large frames from many sources hold only the large lane, at most a share
/// of it per source; a small request (the owner's Pending) is still read.
#[tokio::test(start_paused = true)]
async fn stalled_large_frames_from_many_sources_never_refuse_a_small_request() {
    let shared = ReceiveBudget::default();
    let healthy = shared.for_source(BudgetSource::Endpoint([99; 32])).unwrap();
    let mut held = Vec::new();
    for seed in 1..=16_u8 {
        for _ in 0..4 {
            let connection = shared
                .for_source(BudgetSource::Endpoint([seed; 32]))
                .unwrap();
            let (mut send, mut reading) = header_only(connection, 1_048_576).await;
            let mut refused = false;
            for _ in 0..15 {
                if send.write_all(&vec![0; CHUNK]).await.is_err() {
                    refused = true;
                    break;
                }
                match poll_once(&mut reading).await {
                    Poll::Pending => {}
                    Poll::Ready(_) => {
                        refused = true;
                        break;
                    }
                }
            }
            if !refused {
                held.push((send, reading));
            }
        }
    }
    assert!(RECEIVE_BYTES - shared.available_bytes() <= RECEIVE_BYTES - SMALL_FRAME_RESERVE_BYTES);
    pending_is_admitted(&healthy).await;
    drop(held);
    assert_eq!(shared.available_bytes(), RECEIVE_BYTES);
}
