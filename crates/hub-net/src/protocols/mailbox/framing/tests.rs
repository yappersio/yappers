//! Header admission, encoded-buffer lifetime and fixed receive/write deadlines.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use tokio::io::duplex;

#[tokio::test(start_paused = true)]
async fn oversize_and_non_mailbox_headers_refuse_before_body_reservation() {
    for invalid in 0..3 {
        let budget = ReceiveBudget::default();
        let (mut send, mut recv) = duplex(64);
        let mut header = FrameHeader::new(MessageType::MailboxFrame, 0)
            .unwrap()
            .encode();
        match invalid {
            0 => header[12..16].copy_from_slice(&1_048_577_u32.to_be_bytes()),
            1 => header[8..12].copy_from_slice(&1_u32.to_be_bytes()),
            _ => header[0] = 9,
        }
        send.write_all(&header).await.unwrap();
        assert!(matches!(
            read_frame(&mut recv, &budget).await,
            Err(ClientError::Frame(_))
        ));
        assert_eq!(budget.available_bytes(), RECEIVE_BYTES);
    }
}

#[tokio::test(start_paused = true)]
async fn aggregate_receive_admission_refuses_before_allocating_the_body() {
    let budget = ReceiveBudget::default();
    let held = budget.reserve(RECEIVE_BYTES - 1024).unwrap();
    let (mut send, mut recv) = duplex(8192);
    send.write_all(
        &FrameHeader::new(MessageType::MailboxFrame, 4096)
            .unwrap()
            .encode(),
    )
    .await
    .unwrap();
    // a9123e5ff admits the header alone and charges each arriving body chunk
    // before copying it, so the refusal comes when the first chunk would take
    // the frame past the 1 KiB still free -- still before a body-sized
    // allocation, rather than at the header.
    send.write_all(&[0; 4096]).await.unwrap();
    assert!(matches!(
        read_frame(&mut recv, &budget).await,
        Err(ClientError::Capacity)
    ));
    assert_eq!(budget.available_bytes(), 1024);
    drop(held);
    assert_eq!(budget.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn large_bodies_enforce_progress_after_grace_and_release_on_refusal() {
    let budget = ReceiveBudget::default();
    let (mut send, mut recv) = duplex(64);
    send.write_all(
        &FrameHeader::new(MessageType::MailboxFrame, 262144)
            .unwrap()
            .encode(),
    )
    .await
    .unwrap();
    let began = Instant::now();
    assert!(matches!(
        read_frame(&mut recv, &budget).await,
        Err(ClientError::Progress)
    ));
    assert!(began.elapsed() >= PROGRESS_GRACE);
    assert!(began.elapsed() < FRAME_DEADLINE);
    assert_eq!(budget.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn header_eof_and_blocked_writes_have_fixed_deadlines() {
    let (mut send, mut recv) = duplex(1);
    let began = Instant::now();
    assert!(matches!(
        read_frame(&mut recv, &ReceiveBudget::default()).await,
        Err(ClientError::Timeout)
    ));
    assert_eq!(began.elapsed(), FRAME_DEADLINE);
    assert!(matches!(
        require_end(&mut recv).await,
        Err(ClientError::Timeout)
    ));
    let frame = crate::protocols::mailbox::tests::raw_frame(
        hub_core::mailbox::ops::FrameKind::from_code(20).unwrap(),
        [1; 16],
        Vec::new(),
    );
    assert!(matches!(
        write_frame(&mut send, &frame).await,
        Err(ClientError::Timeout)
    ));
}

#[tokio::test(start_paused = true)]
async fn eof_requires_zero_remaining_bytes() {
    let (mut send, mut recv) = duplex(64);
    send.write_all(&[1]).await.unwrap();
    send.shutdown().await.unwrap();
    assert!(matches!(
        require_end(&mut recv).await,
        Err(ClientError::UnexpectedReply)
    ));
    assert!(require_end(&mut recv).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn final_large_burst_cannot_bypass_an_already_due_progress_tick() {
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };
    let budget = ReceiveBudget::default();
    let (mut send, mut recv) = duplex(128 * 1024);
    send.write_all(
        &FrameHeader::new(MessageType::MailboxFrame, 64 * 1024)
            .unwrap()
            .encode(),
    )
    .await
    .unwrap();
    let mut reading = Box::pin(read_frame(&mut recv, &budget));
    assert!(
        poll_fn(|cx| Poll::Ready(reading.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    // Neither read nor progress branch is polled while time jumps; both are
    // ready on the next poll, so select's branch order cannot affect the result.
    tokio::time::advance(Duration::from_secs(4)).await;
    send.write_all(&vec![0; 64 * 1024]).await.unwrap();
    assert!(matches!(reading.await, Err(ClientError::Progress)));
    assert_eq!(budget.available_bytes(), RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn another_house_message_type_never_enters_the_mailbox_payload_decoder() {
    let budget = ReceiveBudget::default();
    let (mut send, mut recv) = duplex(64);
    send.write_all(&FrameHeader::new(MessageType::Pairing, 0).unwrap().encode())
        .await
        .unwrap();
    assert!(matches!(
        read_frame(&mut recv, &budget).await,
        Err(ClientError::UnexpectedReply)
    ));
    assert_eq!(budget.available_bytes(), RECEIVE_BYTES);
}
