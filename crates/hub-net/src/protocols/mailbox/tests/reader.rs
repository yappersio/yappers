//! Get keeps unknown, malformed and error payload failures local to their ordinal.
use super::*;
use hub_core::mailbox_next::error::{ErrorCode, ErrorReply};

async fn raw_get_server(link: Arc<dyn ScopedLink>, replies: Vec<MailboxFrame>) {
    let (mut auth_stream, request) = incoming(link.as_ref()).await;
    assert_eq!(request.kind, FrameKind::AUTH);
    send(
        &mut auth_stream,
        &[frame(
            FrameKind::AUTH_REPLY,
            request.request_id,
            &auth_reply(),
        )],
    )
    .await;
    let (mut get_stream, request) = incoming(link.as_ref()).await;
    assert_eq!(request.kind, FrameKind::GET);
    send(&mut get_stream, &replies).await;
}

#[tokio::test(start_paused = true)]
async fn unknown_malformed_and_per_item_refusals_preserve_later_results() {
    let (session, link, budget) = pair(8192).await;
    let mut unknown = encode_canonical_body(&gone(1, 0, false)).unwrap();
    unknown.extend_from_slice(&[3, 3, 1, 9]);
    let refusal = ErrorReply {
        code: ErrorCode::NOT_FOUND,
        retry_after_ms: 0,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: Default::default(),
    };
    let task = tokio::spawn(raw_get_server(
        link,
        vec![
            raw_frame(FrameKind::GET_REPLY, [11; 16], unknown),
            raw_frame(FrameKind::GET_REPLY, [11; 16], vec![0]),
            frame(FrameKind::ERROR, [11; 16], &refusal),
            frame(FrameKind::GET_REPLY, [11; 16], &gone(4, 3, true)),
        ],
    ));
    let reader = session.authenticate([10; 16], &auth()).await.unwrap();
    let replies = reader.get([11; 16], &get(&[1, 2, 3, 4])).await.unwrap();
    assert!(matches!(replies[0], Err(ClientError::Unsupported)));
    assert!(matches!(replies[1], Err(ClientError::Canonical(_))));
    assert!(matches!(
        replies[2],
        Err(ClientError::Refused {
            code: ErrorCode::NOT_FOUND,
            ..
        })
    ));
    assert_eq!(replies[3].as_ref().unwrap().id, CopyId::from_bytes([4; 32]));
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn wrong_get_index_last_kind_id_or_incomplete_stream_fails_the_batch() {
    for fault in 0..5 {
        let (session, link, budget) = pair(8192).await;
        let mut first = gone(1, 0, false);
        if fault == 0 {
            first.index = 1;
        }
        if fault == 1 {
            first.last = true;
        }
        let first = frame(FrameKind::GET_REPLY, [13; 16], &first);
        let last = match fault {
            2 => frame(FrameKind::PENDING_REPLY, [13; 16], &pending_reply()),
            3 => frame(FrameKind::GET_REPLY, [99; 16], &gone(2, 1, true)),
            _ => frame(FrameKind::GET_REPLY, [13; 16], &gone(2, 1, true)),
        };
        let responses = if fault == 4 {
            vec![first]
        } else {
            vec![first, last]
        };
        let task = tokio::spawn(raw_get_server(link, responses));
        let reader = session.authenticate([12; 16], &auth()).await.unwrap();
        assert!(reader.get([13; 16], &get(&[1, 2])).await.is_err());
        assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
        task.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_single_whole_request_refusal_does_not_claim_missing_get_items() {
    for ids in [&[1][..], &[1, 2][..]] {
        let (session, link, _) = pair(8192).await;
        let refusal = ErrorReply {
            code: ErrorCode::ADMISSION_DENIED,
            retry_after_ms: 0,
            current_revision: 0,
            unsupported_kind: FrameKind::NONE,
            ext: Default::default(),
        };
        let task = tokio::spawn(raw_get_server(
            link,
            vec![frame(FrameKind::ERROR, [15; 16], &refusal)],
        ));
        let reader = session.authenticate([14; 16], &auth()).await.unwrap();
        assert!(matches!(
            reader.get([15; 16], &get(ids)).await,
            Err(ClientError::Refused {
                code: ErrorCode::ADMISSION_DENIED,
                ..
            })
        ));
        task.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn empty_pending_is_valid_but_more_requires_a_forward_scan_hint() {
    for more in [false, true] {
        let (session, link, _) = pair(8192).await;
        let task = tokio::spawn(async move {
            let (mut auth_stream, request) = incoming(link.as_ref()).await;
            send(
                &mut auth_stream,
                &[frame(
                    FrameKind::AUTH_REPLY,
                    request.request_id,
                    &auth_reply(),
                )],
            )
            .await;
            let (mut pending_stream, request) = incoming(link.as_ref()).await;
            let mut reply = pending_reply();
            reply.more = more;
            send(
                &mut pending_stream,
                &[frame(FrameKind::PENDING_REPLY, request.request_id, &reply)],
            )
            .await;
        });
        let reader = session.authenticate([16; 16], &auth()).await.unwrap();
        let result = reader.pending([17; 16], &pending()).await;
        if more {
            assert!(matches!(result, Err(ClientError::UnexpectedReply)));
        } else {
            assert!(result.unwrap().items.is_empty());
        }
        task.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn get_never_returns_more_understood_copy_bytes_than_the_callers_budget() {
    let (session, link, _) = pair(8192).await;
    let body = copy(CopyId::from_bytes([1; 32]));
    let reply = GetReply {
        index: 0,
        last: true,
        state: GetState::BODY,
        id: CopyId::from_bytes([1; 32]),
        copy: Some(CanonicalBytes::from_value(&body).unwrap()),
        ext: Default::default(),
    };
    let task = tokio::spawn(raw_get_server(
        link,
        vec![frame(FrameKind::GET_REPLY, [19; 16], &reply)],
    ));
    let reader = session.authenticate([18; 16], &auth()).await.unwrap();
    let mut request = get(&[1]);
    request.byte_budget = u32::try_from(encode_canonical_body(&body).unwrap().len() - 1).unwrap();
    assert!(matches!(
        reader.get([19; 16], &request).await,
        Err(ClientError::UnexpectedReply)
    ));
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn unknown_get_payloads_still_obey_the_requested_complete_wire_budget() {
    let (session, link, budget) = pair(8192).await;
    let reply = GetReply {
        index: 0,
        last: true,
        state: GetState::BODY,
        id: CopyId::from_bytes([1; 32]),
        copy: Some(CanonicalBytes::from_value(&copy(CopyId::from_bytes([1; 32]))).unwrap()),
        ext: Default::default(),
    };
    let mut unknown = encode_canonical_body(&reply).unwrap();
    unknown.extend_from_slice(&[3, 3, 1, 9]);
    let task = tokio::spawn(raw_get_server(
        link,
        vec![raw_frame(FrameKind::GET_REPLY, [23; 16], unknown)],
    ));
    let reader = session.authenticate([22; 16], &auth()).await.unwrap();
    let mut request = get(&[1]);
    request.byte_budget = 1024;
    assert!(matches!(
        reader.get([23; 16], &request).await,
        Err(ClientError::UnexpectedReply)
    ));
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn final_item_error_is_bound_by_exact_count_and_eof() {
    let (session, link, _) = pair(8192).await;
    let refusal = ErrorReply {
        code: ErrorCode::NOT_FOUND,
        retry_after_ms: 0,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: Default::default(),
    };
    let task = tokio::spawn(raw_get_server(
        link,
        vec![
            frame(FrameKind::GET_REPLY, [50; 16], &gone(1, 0, false)),
            frame(FrameKind::ERROR, [50; 16], &refusal),
        ],
    ));
    let reader = session.authenticate([49; 16], &auth()).await.unwrap();
    let replies = reader.get([50; 16], &get(&[1, 2])).await.unwrap();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].as_ref().unwrap().id, CopyId::from_bytes([1; 32]));
    assert!(matches!(
        replies[1],
        Err(ClientError::Refused {
            code: ErrorCode::NOT_FOUND,
            ..
        })
    ));
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn partial_next_header_after_an_error_is_not_a_whole_request_refusal() {
    let (session, link, _) = pair(8192).await;
    let task = tokio::spawn(async move {
        let (mut stream, request) = incoming(link.as_ref()).await;
        send(
            &mut stream,
            &[frame(
                FrameKind::AUTH_REPLY,
                request.request_id,
                &auth_reply(),
            )],
        )
        .await;
        let (mut stream, request) = incoming(link.as_ref()).await;
        let refusal = ErrorReply {
            code: ErrorCode::NOT_FOUND,
            retry_after_ms: 0,
            current_revision: 0,
            unsupported_kind: FrameKind::NONE,
            ext: Default::default(),
        };
        framing::write_frame(
            &mut stream,
            &frame(FrameKind::ERROR, request.request_id, &refusal),
        )
        .await
        .unwrap();
        stream.write_all(&[0]).await.unwrap();
        stream.shutdown().await.unwrap();
    });
    let reader = session.authenticate([51; 16], &auth()).await.unwrap();
    assert!(matches!(reader.get([52; 16], &get(&[1, 2])).await,
        Err(ClientError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof));
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn future_critical_whole_get_error_stays_scoped_and_preserves_later_pending() {
    for ids in [&[1][..], &[1, 2][..]] {
        let (session, link, budget) = pair(8192).await;
        let refusal = ErrorReply {
            code: ErrorCode::ADMISSION_DENIED,
            retry_after_ms: 0,
            current_revision: 0,
            unsupported_kind: FrameKind::NONE,
            ext: Default::default(),
        };
        let mut payload = encode_canonical_body(&refusal).unwrap();
        payload.extend_from_slice(&[3, 3, 1, 9]);
        let expected_payload = payload.clone();
        let task = tokio::spawn(async move {
            let (mut stream, request) = incoming(link.as_ref()).await;
            send(
                &mut stream,
                &[frame(
                    FrameKind::AUTH_REPLY,
                    request.request_id,
                    &auth_reply(),
                )],
            )
            .await;
            for _ in 0..2 {
                let (mut stream, request) = incoming(link.as_ref()).await;
                assert_eq!(request.kind, FrameKind::GET);
                send(
                    &mut stream,
                    &[raw_frame(
                        FrameKind::ERROR,
                        request.request_id,
                        payload.clone(),
                    )],
                )
                .await;
            }
            let (mut stream, request) = incoming(link.as_ref()).await;
            assert_eq!(request.kind, FrameKind::PENDING);
            send(
                &mut stream,
                &[frame(
                    FrameKind::PENDING_REPLY,
                    request.request_id,
                    &pending_reply(),
                )],
            )
            .await;
        });
        let reader = session.authenticate([55; 16], &auth()).await.unwrap();
        let request = session.frame([60; 16], FrameKind::GET, &get(ids)).unwrap();
        let raw = session.exchange(request, ids.len()).await.unwrap();
        assert_eq!(raw.frames().len(), 1);
        let exact = &raw.frames()[0];
        assert_eq!(exact.frame.kind, FrameKind::ERROR);
        assert_eq!(exact.frame.request_id, [60; 16]);
        assert_eq!(exact.frame.payload.as_slice(), expected_payload);
        assert!(matches!(
            exact.payload,
            hub_core::mailbox_next::frame_decode::PayloadStatus::Unknown { .. }
        ));
        let expected = hub_core::codec::encode_wire_frame(&raw_frame(
            FrameKind::ERROR,
            [60; 16],
            expected_payload,
        ))
        .unwrap();
        assert_eq!(
            hub_core::codec::encode_wire_frame(&exact.frame).unwrap(),
            expected
        );
        assert_eq!(raw.received_bytes(), expected.len());
        assert_eq!(
            budget.available_bytes(),
            framing::RECEIVE_BYTES - expected.len()
        );
        drop(raw);
        assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
        assert!(matches!(
            reader.get([56; 16], &get(ids)).await,
            Err(ClientError::Unsupported)
        ));
        assert!(
            reader
                .pending([57; 16], &pending())
                .await
                .unwrap()
                .items
                .is_empty()
        );
        task.await.unwrap();
    }
}
