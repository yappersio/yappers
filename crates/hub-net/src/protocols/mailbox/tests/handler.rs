//! Unknown and malformed streams remain effect-free and preserve healthy siblings.
use super::*;
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    frame_decode::PayloadStatus,
};

#[tokio::test(start_paused = true)]
async fn unknown_and_malformed_requests_never_reach_service_and_session_continues() {
    let (session, link, _) = pair(8192).await;
    let service = Echo::default();
    let calls = Arc::clone(&service.calls);
    let handler = MailboxHandler::new(service);
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    for (kind, payload, code) in [
        (
            FrameKind::from_code(20).unwrap(),
            Vec::new(),
            ErrorCode::UNSUPPORTED,
        ),
        (FrameKind::PENDING, vec![0], ErrorCode::MALFORMED),
        (
            FrameKind::PENDING,
            vec![0, 1, 3, 3, 1, 9],
            ErrorCode::UNSUPPORTED,
        ),
    ] {
        let result = session
            .exchange(raw_frame(kind, [1; 16], payload), 1)
            .await
            .unwrap();
        assert!(matches!(result.frames()[0].payload, PayloadStatus::Known));
        let error: ErrorReply =
            decode_canonical_body(result.frames()[0].frame.payload.as_slice()).unwrap();
        assert_eq!(error.code, code);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    session
        .exchange(frame(FrameKind::PENDING, [2; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    session.0.link.close(0, b"test done");
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_complete_request_requires_eof_before_any_service_effect() {
    let (session, link, _) = pair(8192).await;
    let service = Echo::default();
    let calls = Arc::clone(&service.calls);
    let handler = MailboxHandler::new(service);
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let (mut send_stream, mut recv) = session.0.link.open_bi().await.unwrap();
    framing::write_frame(
        &mut send_stream,
        &frame(FrameKind::PENDING, [3; 16], &pending()),
    )
    .await
    .unwrap();
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    send_stream.write_all(&[7]).await.unwrap();
    send_stream.shutdown().await.unwrap();
    assert!(
        framing::read_frame(&mut recv, &ReceiveBudget::default())
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    session
        .exchange(frame(FrameKind::PENDING, [4; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    session.0.link.close(0, b"test done");
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn completed_work_frees_slots_while_slow_reader_holds_only_exact_response_bytes() {
    let (session, link, budget) = pair(64).await;
    let service = Echo {
        large: true,
        ..Echo::default()
    };
    let calls = Arc::clone(&service.calls);
    let drops = Arc::clone(&service.drops);
    let handler = MailboxHandler::new(service);
    let inspection = handler.clone();
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let (mut send_stream, mut recv) = session.0.link.open_bi().await.unwrap();
    framing::write_frame(
        &mut send_stream,
        &frame(FrameKind::GET, [5; 16], &get(&[7])),
    )
    .await
    .unwrap();
    send_stream.shutdown().await.unwrap();
    while calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    let expected = hub_core::codec::encode_wire_frame(&frame(
        FrameKind::GET_REPLY,
        [5; 16],
        &GetReply {
            index: 0,
            last: true,
            state: GetState::BODY,
            id: CopyId::from_bytes([7; 32]),
            copy: Some(CanonicalBytes::from_value(&copy(CopyId::from_bytes([7; 32]))).unwrap()),
            ext: Default::default(),
        },
    ))
    .unwrap()
    .len();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES - expected
    );
    let response = framing::read_frame(&mut recv, &budget).await.unwrap();
    framing::require_end(&mut recv).await.unwrap();
    assert_eq!(response.decoded().frame.kind, FrameKind::GET_REPLY);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(
        inspection.response_available_bytes(),
        framing::RECEIVE_BYTES
    );
    session.0.link.close(0, b"test done");
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn auth_identity_and_exporter_are_shared_only_on_the_exact_connection() {
    let network = MemoryNetwork::new();
    let service = Echo::default();
    let calls = Arc::clone(&service.calls);
    let handler = MailboxHandler::new(service);
    let (first, link, _) = pair_on(&network).await;
    let server_binding = SessionBinding::for_server(endpoint(23), link.as_ref()).unwrap();
    assert_eq!(server_binding.exporter(), first.binding().exporter());
    assert_eq!(server_binding.remote_endpoint(), &endpoint(22));
    let first_handler = handler.clone();
    let server_a = tokio::spawn(async move {
        first_handler.accept_link(endpoint(23), link).await.unwrap();
    });
    first.authenticate([6; 16], &auth()).await.unwrap();
    first.clone().authenticate([7; 16], &auth()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let mut other = auth();
    other.slot = SlotId::from_bytes([9; 16]);
    assert!(matches!(
        first.authenticate([8; 16], &other).await,
        Err(ClientError::Authentication)
    ));
    let (second, link, _) = pair_on(&network).await;
    assert_ne!(first.binding().exporter(), second.binding().exporter());
    let server_b = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    second.authenticate([9; 16], &auth()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    first.0.link.close(0, b"test done");
    second.0.link.close(0, b"test done");
    server_a.await.unwrap();
    server_b.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn frame_and_eof_share_one_five_second_inbound_deadline() {
    let (session, link, _) = pair(8192).await;
    let service = Echo::default();
    let calls = Arc::clone(&service.calls);
    let handler = MailboxHandler::new(service);
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let (mut send_stream, mut recv) = session.0.link.open_bi().await.unwrap();
    let bytes =
        hub_core::codec::encode_wire_frame(&frame(FrameKind::PENDING, [20; 16], &pending()))
            .unwrap();
    let began = tokio::time::Instant::now();
    send_stream.write_all(&bytes[..1]).await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(3)).await;
    send_stream.write_all(&bytes[1..]).await.unwrap();
    assert!(
        framing::read_frame(&mut recv, &ReceiveBudget::default())
            .await
            .is_err()
    );
    assert_eq!(began.elapsed(), framing::FRAME_DEADLINE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    session.0.link.close(0, b"test done");
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn duplicate_id_is_reserved_before_a_second_request_waits_for_eof() {
    let (session, link, _) = pair(64).await;
    let service = Echo {
        large: true,
        ..Echo::default()
    };
    let calls = Arc::clone(&service.calls);
    let drops = Arc::clone(&service.drops);
    let handler = MailboxHandler::new(service);
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let (mut first_send, first_recv) = session.0.link.open_bi().await.unwrap();
    framing::write_frame(
        &mut first_send,
        &frame(FrameKind::GET, [21; 16], &get(&[7])),
    )
    .await
    .unwrap();
    first_send.shutdown().await.unwrap();
    while calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    let (mut duplicate, mut recv) = session.0.link.open_bi().await.unwrap();
    let began = tokio::time::Instant::now();
    framing::write_frame(
        &mut duplicate,
        &frame(FrameKind::PENDING, [21; 16], &pending()),
    )
    .await
    .unwrap();
    // Deliberately retain the open send direction: ID rejection precedes EOF.
    let response = framing::read_frame(&mut recv, &ReceiveBudget::default())
        .await
        .unwrap();
    let error: ErrorReply =
        decode_canonical_body(response.decoded().frame.payload.as_slice()).unwrap();
    assert_eq!(error.code, ErrorCode::MALFORMED);
    assert_eq!(began.elapsed(), std::time::Duration::ZERO);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(first_recv);
    session.0.link.close(0, b"test done");
    task.await.unwrap();
}

/// A connection that never proves an account is closed in the end, however regularly it asks,
/// so free endpoint ids cannot hold the strangers' places with a frame a minute.
#[tokio::test(start_paused = true)]
async fn a_connection_that_never_proves_an_account_is_closed() {
    let (session, link, _) = pair(8192).await;
    let handler = MailboxHandler::new(Echo::default());
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let started = tokio::time::Instant::now();
    let mut answered = 0;
    while session
        .exchange(frame(FrameKind::PENDING, [answered + 1; 16], &pending()), 1)
        .await
        .is_ok()
    {
        answered += 1;
        assert!(answered < 10, "still open after {:?}", started.elapsed());
        tokio::time::sleep(std::time::Duration::from_secs(50)).await;
    }
    assert_eq!(answered, 4, "a signup's work offer fits in its time");
    task.await.unwrap();
}
