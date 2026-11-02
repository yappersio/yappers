//! Auth refreshes reconciliation evidence and request metadata keeps exact wire accounting.

use super::*;

#[tokio::test(start_paused = true)]
async fn every_auth_refreshes_rebuilding_state_digest_revision_and_time() {
    let (session, link, _) = pair(8192).await;
    let server = tokio::spawn(async move {
        for revision in 1_u8..=2 {
            let (mut stream, request) = incoming(link.as_ref()).await;
            assert_eq!(request.kind, FrameKind::AUTH);
            let mut reply = auth_reply();
            reply.incarnation = [revision; 16];
            reply.grant_digest = [revision; 32];
            reply.roster_hash = [revision + 2; 32];
            reply.control_revision = u64::from(revision);
            reply.server_time_ms = Some(u64::from(revision) * 1000);
            reply.state = if revision == 1 {
                AuthState::REBUILDING
            } else {
                AuthState::READY
            };
            send(
                &mut stream,
                &[frame(FrameKind::AUTH_REPLY, request.request_id, &reply)],
            )
            .await;
        }
    });
    let first = session.authenticate([46; 16], &auth()).await.unwrap();
    let second = session
        .clone()
        .authenticate([47; 16], &auth())
        .await
        .unwrap();
    let before = first.authentication_reply();
    let after = second.authentication_reply();
    assert_eq!(before.state, AuthState::REBUILDING);
    assert_eq!(after.state, AuthState::READY);
    assert_eq!(after.control_revision, 2);
    assert_eq!(after.server_time_ms, Some(2000));
    assert_ne!(before.incarnation, after.incarnation);
    assert_ne!(before.grant_digest, after.grant_digest);
    assert_ne!(before.roster_hash, after.roster_hash);
    assert_eq!(first.role(), second.role());
    server.await.unwrap();
}

#[derive(Debug, Default)]
struct CountWire(AtomicUsize);
impl MailboxService for CountWire {
    type Session = ();
    fn session(&self, _binding: SessionBinding) -> Self::Session {}
    async fn handle(
        &self,
        _session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let (request, received_wire_bytes, resources) = request.into_parts();
        let (receive, response) = resources.into_parts();
        self.0.store(received_wire_bytes, Ordering::SeqCst);
        let frames = vec![frame(
            FrameKind::PENDING_REPLY,
            request.request_id,
            &pending_reply(),
        )];
        drop(request);
        drop(receive);
        response.prepare(frames)
    }
}

#[tokio::test(start_paused = true)]
async fn service_receives_exact_wire_size_including_retained_ignorable_fields() {
    let (session, link, _) = pair(8192).await;
    let service = Arc::new(CountWire::default());
    let handler = MailboxHandler::new(service.clone());
    let serving = tokio::spawn(async move {
        handler.accept_link(endpoint(23), link).await.unwrap();
    });
    let mut body = encode_canonical_body(&pending()).unwrap();
    body.extend_from_slice(&[21, 2, 19]); // E64: region length, even field, value length.
    body.extend_from_slice(&[7; 19]);
    let request = raw_frame(FrameKind::PENDING, [48; 16], body);
    let mut envelope = encode_canonical_body(&request).unwrap();
    envelope.extend_from_slice(&[15, 2, 13]);
    envelope.extend_from_slice(&[8; 13]);
    let request: MailboxFrame = decode_canonical_body(&envelope).unwrap();
    let expected = hub_core::codec::encode_wire_frame(&request).unwrap().len();
    session.exchange(request, 1).await.unwrap();
    assert_eq!(service.0.load(Ordering::SeqCst), expected);
    session.0.link.close(0, b"test done");
    serving.await.unwrap();
}
