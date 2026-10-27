//! Complete response envelopes remain charged while retained, including cancellation.
use super::*;

#[tokio::test(start_paused = true)]
async fn returned_response_frames_keep_the_receive_allowance_until_dropped() {
    let (session, link, budget) = pair(8192).await;
    let task = tokio::spawn(async move {
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        send(
            &mut send_stream,
            &[frame(
                FrameKind::PENDING_REPLY,
                request.request_id,
                &pending_reply(),
            )],
        )
        .await;
    });
    let responses = session
        .exchange(frame(FrameKind::PENDING, [1; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(responses.frames().len(), 1);
    assert!(budget.available_bytes() < framing::RECEIVE_BYTES);
    assert_eq!(
        framing::RECEIVE_BYTES - budget.available_bytes(),
        responses.received_bytes()
    );
    assert_eq!(
        responses.received_bytes(),
        hub_core::codec::encode_wire_frame(&responses.frames()[0].frame)
            .unwrap()
            .len()
    );
    drop(responses);
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn active_request_ids_are_unique_but_reusable_after_complete_exchange() {
    let (session, link, _) = pair(8192).await;
    let (ready, received) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        ready.send(()).unwrap();
        released.await.unwrap();
        send(
            &mut send_stream,
            &[frame(
                FrameKind::PENDING_REPLY,
                request.request_id,
                &pending_reply(),
            )],
        )
        .await;
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        send(
            &mut send_stream,
            &[frame(
                FrameKind::PENDING_REPLY,
                request.request_id,
                &pending_reply(),
            )],
        )
        .await;
    });
    let clone = session.clone();
    let first = tokio::spawn(async move {
        clone
            .exchange(frame(FrameKind::PENDING, [2; 16], &pending()), 1)
            .await
    });
    received.await.unwrap();
    assert!(matches!(
        session
            .exchange(frame(FrameKind::PENDING, [2; 16], &pending()), 1)
            .await,
        Err(ClientError::RequestIdentity)
    ));
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    session
        .exchange(frame(FrameKind::PENDING, [2; 16], &pending()), 1)
        .await
        .unwrap();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_wrong_response_id_or_trailing_byte_does_not_poison_the_next_stream() {
    for bad_id in [false, true] {
        let (session, link, budget) = pair(8192).await;
        let task = tokio::spawn(async move {
            let (mut send_stream, request) = incoming(link.as_ref()).await;
            let id = if bad_id { [99; 16] } else { request.request_id };
            framing::write_frame(
                &mut send_stream,
                &frame(FrameKind::PENDING_REPLY, id, &pending_reply()),
            )
            .await
            .unwrap();
            if !bad_id {
                send_stream.write_all(&[7]).await.unwrap();
            }
            send_stream.shutdown().await.unwrap();
            let (mut send_stream, request) = incoming(link.as_ref()).await;
            send(
                &mut send_stream,
                &[frame(
                    FrameKind::PENDING_REPLY,
                    request.request_id,
                    &pending_reply(),
                )],
            )
            .await;
        });
        assert!(matches!(
            session
                .exchange(frame(FrameKind::PENDING, [3; 16], &pending()), 1)
                .await,
            Err(ClientError::UnexpectedReply)
        ));
        assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
        session
            .exchange(frame(FrameKind::PENDING, [4; 16], &pending()), 1)
            .await
            .unwrap();
        task.await.unwrap();
    }
}

#[test]
fn connection_active_request_limit_is_bounded_and_cancellation_releases_identity() {
    let active = binding::ActiveRequests::default();
    let mut guards = Vec::new();
    for value in 1..=32 {
        guards.push(active.enter([value; 16]).unwrap());
    }
    assert!(matches!(active.enter([33; 16]), Err(ClientError::Capacity)));
    drop(guards.pop());
    active.enter([32; 16]).unwrap();
    assert!(matches!(
        active.enter([0; 16]),
        Err(ClientError::RequestIdentity)
    ));
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_partial_response_releases_bytes_and_the_active_id() {
    let (session, link, budget) = pair(64).await;
    let (ready, received) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        let body = encode_canonical_body(&frame(
            FrameKind::PENDING_REPLY,
            request.request_id,
            &pending_reply(),
        ))
        .unwrap();
        let header = hub_core::frame::FrameHeader::new(
            hub_core::message::MessageType::MailboxFrame,
            body.len(),
        )
        .unwrap();
        send_stream.write_all(&header.encode()).await.unwrap();
        send_stream.write_all(&body[..1]).await.unwrap();
        ready.send(()).unwrap();
        released.await.unwrap();
        drop(send_stream);
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        send(
            &mut send_stream,
            &[frame(
                FrameKind::PENDING_REPLY,
                request.request_id,
                &pending_reply(),
            )],
        )
        .await;
    });
    let clone = session.clone();
    let partial = tokio::spawn(async move {
        clone
            .exchange(frame(FrameKind::PENDING, [30; 16], &pending()), 1)
            .await
    });
    received.await.unwrap();
    while budget.available_bytes() == framing::RECEIVE_BYTES {
        tokio::task::yield_now().await;
    }
    partial.abort();
    assert!(matches!(partial.await, Err(error) if error.is_cancelled()));
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
    release.send(()).unwrap();
    session
        .exchange(frame(FrameKind::PENDING, [30; 16], &pending()), 1)
        .await
        .unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn a_typed_budget_reset_is_retry_later_and_the_exact_session_remains_usable() {
    let (session, link, _) = pair(4096).await;
    let server = tokio::spawn(async move {
        let (mut send_stream, mut receive) = link.accept_bi_controlled().await.unwrap();
        let request = framing::read_frame(&mut receive, &ReceiveBudget::default())
            .await
            .unwrap();
        framing::require_end(&mut receive).await.unwrap();
        assert_eq!(request.decoded().frame.kind, FrameKind::PENDING);
        send_stream
            .as_mut()
            .get_mut()
            .reset(BACKPRESSURE_CODE)
            .unwrap();
        receive.as_mut().get_mut().stop(BACKPRESSURE_CODE).unwrap();
        let (mut send_stream, request) = incoming(link.as_ref()).await;
        send(
            &mut send_stream,
            &[frame(
                FrameKind::PENDING_REPLY,
                request.request_id,
                &pending_reply(),
            )],
        )
        .await;
    });
    assert!(matches!(
        session
            .exchange(frame(FrameKind::PENDING, [91; 16], &pending()), 1)
            .await,
        Err(ClientError::Refused {
            code: hub_core::mailbox_next::error::ErrorCode::RETRY_LATER,
            ..
        })
    ));
    let response = session
        .exchange(frame(FrameKind::PENDING, [92; 16], &pending()), 1)
        .await
        .unwrap();
    assert_eq!(response.frames().len(), 1);
    server.await.unwrap();
}
