//! Exact record replies preserve Unknown under a strict complete-wire ceiling.
use super::*;
use hub_core::mailbox_next::{
    records::RecordKind,
    requests::{RecordGet, RecordReadProof},
};
fn request() -> RecordGet {
    RecordGet {
        kind: RecordKind::ACCOUNT_AUTHORITY,
        record_id: None,
        page_index: 0,
        read_proof: Some(
            CanonicalBytes::from_value(&RecordReadProof {
                grant_id: GrantId::from_bytes([1; 16]),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        ext: Default::default(),
    }
}
#[tokio::test(start_paused = true)]
async fn record_header_above_complete_reply_bound_is_rejected_before_body_allocation() {
    let (session, link, budget) = pair(8192).await;
    let server = tokio::spawn(async move {
        let (mut stream, _) = incoming(link.as_ref()).await;
        let header = hub_core::frame::FrameHeader::new(
            hub_core::message::MessageType::MailboxFrame,
            MailboxSession::RECORD_GET_REPLY_WIRE_BYTES,
        )
        .unwrap();
        stream.write_all(&header.encode()).await.unwrap();
        stream.shutdown().await.unwrap();
    });
    assert!(matches!(
        session
            .record_get_exact(
                [97; 16],
                &request(),
                MailboxSession::RECORD_GET_REPLY_WIRE_BYTES
            )
            .await,
        Err(ClientError::UnexpectedReply)
    ));
    server.await.unwrap();
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
}
#[tokio::test(start_paused = true)]
async fn exact_unknown_record_frame_keeps_receive_guard_and_request_identity() {
    let (session, link, budget) = pair(8192).await;
    let server = tokio::spawn(async move {
        let (mut stream, request) = incoming(link.as_ref()).await;
        let frame = raw_frame(FrameKind::RECORD_GET_REPLY, request.request_id, vec![0]);
        let mut body = encode_canonical_body(&frame).unwrap();
        body.extend_from_slice(&[3, 3, 1, 7]);
        let header = hub_core::frame::FrameHeader::new(
            hub_core::message::MessageType::MailboxFrame,
            body.len(),
        )
        .unwrap();
        stream.write_all(&header.encode()).await.unwrap();
        stream.write_all(&body).await.unwrap();
        stream.shutdown().await.unwrap();
        body
    });
    let frames = session
        .record_get_exact(
            [98; 16],
            &request(),
            MailboxSession::RECORD_GET_REPLY_WIRE_BYTES,
        )
        .await
        .unwrap();
    let body = server.await.unwrap();
    assert_eq!(
        frames.received_bytes(),
        body.len() + hub_core::frame::FRAME_HEADER_LEN
    );
    let frame = frames.frames().first().unwrap();
    assert_eq!(encode_canonical_body(&frame.frame).unwrap(), body);
    assert!(matches!(
        MailboxSession::decode_record_get_reply(frame, [98; 16], &request()),
        Err(ClientError::Unsupported)
    ));
    assert!(matches!(
        MailboxSession::decode_record_get_reply(frame, [99; 16], &request()),
        Err(ClientError::UnexpectedReply)
    ));
    assert!(budget.available_bytes() < framing::RECEIVE_BYTES);
    drop(frames);
    assert_eq!(budget.available_bytes(), framing::RECEIVE_BYTES);
}
