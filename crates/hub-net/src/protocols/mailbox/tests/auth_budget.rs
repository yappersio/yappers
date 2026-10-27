//! Auth setup has a complete-wire bound and local allowance refusal sends nothing.
use super::*;

#[tokio::test(start_paused = true)]
async fn insufficient_auth_allowance_preserves_connection_and_sends_no_request() {
    let (session, link, budget) = pair(8192).await;
    assert!(matches!(
        session
            .authenticate_bounded([91; 16], &auth(), AUTH_REPLY_WIRE_BYTES - 1)
            .await,
        Err(ClientError::Capacity)
    ));
    let server = tokio::spawn(async move {
        let (mut stream, request) = incoming(link.as_ref()).await;
        assert_eq!(request.request_id, [92; 16]);
        send(
            &mut stream,
            &[frame(
                FrameKind::AUTH_REPLY,
                request.request_id,
                &auth_reply(),
            )],
        )
        .await;
    });
    session
        .authenticate_bounded([92; 16], &auth(), AUTH_REPLY_WIRE_BYTES)
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
}

#[tokio::test(start_paused = true)]
async fn oversized_future_auth_response_is_refused_before_body_reservation() {
    let (session, link, budget) = pair(8192).await;
    let server = tokio::spawn(async move {
        let (mut stream, request) = incoming(link.as_ref()).await;
        let unknown: FrameKind = postcard::from_bytes(&[0xf0, 0x01]).unwrap();
        send(
            &mut stream,
            &[raw_frame(unknown, request.request_id, vec![7; 4096])],
        )
        .await;
    });
    assert!(matches!(
        session.authenticate([93; 16], &auth()).await,
        Err(ClientError::UnexpectedReply)
    ));
    server.await.unwrap();
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
}
