//! Proof rejection is independent of held history; malformed/reply streams cannot loop.
use super::*;

fn outcome(reply: &FriendRecoveryFrame, id: [u8; 16]) -> FriendRecoveryOutcome {
    assert_eq!(reply.request_id, id);
    assert_eq!(reply.kind, FriendRecoveryKind::OUTCOME);
    decode_canonical_body(reply.payload.as_slice()).unwrap()
}

#[tokio::test]
async fn unknown_requests_and_critical_regions_get_exact_unsupported_then_read_succeeds() {
    let f = Fixture::new();
    let service = f.service(Mode::History);
    let calls = Arc::clone(&service.calls);
    let (link, task) = start(service).await;
    for kind in [2, 127] {
        let request = FriendRecoveryFrame {
            kind: FriendRecoveryKind::from_code(kind).unwrap(),
            request_id: [8; 16],
            payload: BoundedBytes::new(vec![9]).unwrap(),
            ext: Default::default(),
        };
        let reply = raw(&link, &request).await.unwrap();
        let result = outcome(&reply, request.request_id);
        assert_eq!(result.code, Outcome::UNSUPPORTED);
        assert_eq!(result.unsupported_kind.code(), kind);
    }
    let mut request = frame(FriendRecoveryKind::READ, [1; 16], &f.request()).unwrap();
    request.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
    let reply = raw(&link, &request).await.unwrap();
    assert_eq!(
        outcome(&reply, [1; 16]).unsupported_kind,
        FriendRecoveryKind::READ
    );
    let mut read = f.request();
    read.unsigned.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
    let request = FriendRecoveryFrame {
        kind: FriendRecoveryKind::READ,
        request_id: [1; 16],
        payload: BoundedBytes::new(postcard::to_allocvec(&read).unwrap()).unwrap(),
        ext: Default::default(),
    };
    let reply = raw(&link, &request).await.unwrap();
    assert_eq!(outcome(&reply, [1; 16]).code, Outcome::UNSUPPORTED);
    assert_eq!(
        outcome(&reply, [1; 16]).unsupported_kind,
        FriendRecoveryKind::READ
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    FriendRecoveryClient::new()
        .fetch_on_link(endpoint(71), Arc::clone(&link), &f.request())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    link.close(0, b"done");
    task.await.unwrap();
}

#[tokio::test]
async fn bad_proofs_have_identical_rejection_before_either_held_or_missing_lookup() {
    let f = Fixture::new();
    let mut answers = Vec::new();
    for mode in [Mode::History, Mode::NotFound] {
        let service = f.service(mode);
        let calls = Arc::clone(&service.calls);
        let (link, task) = start(service).await;
        let mut forged = f.request();
        forged.root_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
        let reply = raw(
            &link,
            &frame(FriendRecoveryKind::READ, [1; 16], &forged).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(outcome(&reply, [1; 16]).code, Outcome::REJECTED);
        answers.push(encode_canonical_body(&reply).unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        link.close(0, b"done");
        task.await.unwrap();
    }
    assert_eq!(answers.first(), answers.get(1));
}

#[tokio::test]
async fn frame_id_cursor_and_own_account_are_rejected_without_lookup() {
    let f = Fixture::new();
    for change in 0..3 {
        let mut service = f.service(Mode::History);
        if change == 2 {
            service.local = f.root.account_id();
        }
        let calls = Arc::clone(&service.calls);
        let (link, task) = start(service).await;
        let mut request = f.request();
        if change == 1 {
            let mut unsigned = request.unsigned;
            unsigned.expected = Some(f.snapshot.commitment.clone());
            unsigned.after = Some(f.operations.first().unwrap().unsigned.governance_op_id);
            request = f.root.sign_friend_recovery_read(unsigned).unwrap();
        }
        let id = if change == 0 { [9; 16] } else { [1; 16] };
        let reply = raw(
            &link,
            &frame(FriendRecoveryKind::READ, id, &request).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(outcome(&reply, id).code, Outcome::REJECTED);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        link.close(0, b"done");
        task.await.unwrap();
    }
}

#[tokio::test]
async fn reply_kinds_reset_without_a_response_and_the_same_connection_still_reads() {
    let f = Fixture::new();
    let (link, task) = start(f.service(Mode::History)).await;
    let response = frame(
        FriendRecoveryKind::OUTCOME,
        [1; 16],
        &FriendRecoveryOutcome {
            code: Outcome::NOT_FOUND,
            unsupported_kind: FriendRecoveryKind::NONE,
            ext: Default::default(),
        },
    )
    .unwrap();
    assert!(raw(&link, &response).await.is_err());
    FriendRecoveryClient::new()
        .fetch_on_link(endpoint(71), Arc::clone(&link), &f.request())
        .await
        .unwrap();
    link.close(0, b"done");
    task.await.unwrap();
}

#[tokio::test]
async fn invalid_envelopes_reset_and_a_malformed_read_rejects_before_lookup() {
    let f = Fixture::new();
    let service = f.service(Mode::History);
    let calls = Arc::clone(&service.calls);
    let (link, task) = start(service).await;
    for change in 0..4 {
        let mut request = frame(FriendRecoveryKind::READ, [1; 16], &f.request()).unwrap();
        // A real nonempty region avoids confounding these individual rejections
        // with the standalone codec's omitted-empty-region canonical rule.
        request.ext = postcard::from_bytes(&[3, 2, 1, 7]).unwrap();
        match change {
            0 => request.request_id = [0; 16],
            1 => request.kind = FriendRecoveryKind::NONE,
            2 => request.payload = BoundedBytes::new(vec![0; 8193]).unwrap(),
            _ => request.payload = BoundedBytes::new(vec![1]).unwrap(),
        }
        let (mut send, mut recv) = link.open_bi_controlled().await.unwrap();
        let wire = hub_core::frame::encode_frame(
            hub_core::message::MessageType::FriendRecoveryFrame,
            &postcard::to_allocvec(&request).unwrap(),
        )
        .unwrap();
        send.write_all(&wire).await.unwrap();
        send.shutdown().await.unwrap();
        let deadline = framing::deadline().unwrap();
        let mut budget = crate::AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
        let reply = framing::read(&mut recv, deadline, &mut budget, None).await;
        if change == 3 {
            let reply = reply.unwrap();
            assert_eq!(
                outcome(&reply.frame, request.request_id).code,
                Outcome::REJECTED
            );
        } else {
            assert!(reply.is_err());
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    FriendRecoveryClient::new()
        .fetch_on_link(endpoint(71), Arc::clone(&link), &f.request())
        .await
        .unwrap();
    link.close(0, b"done");
    task.await.unwrap();
}

#[tokio::test]
async fn expected_commitment_mismatch_is_authenticated_not_found() {
    let f = Fixture::new();
    let (link, task) = start(f.service(Mode::History)).await;
    let mut unsigned = f.request().unsigned;
    let mut expected = f.snapshot.commitment.clone();
    expected.target_manifest_generation += 1;
    unsigned.expected = Some(expected);
    let request = f.root.sign_friend_recovery_read(unsigned).unwrap();
    let reply = raw(
        &link,
        &frame(FriendRecoveryKind::READ, [1; 16], &request).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(outcome(&reply, [1; 16]).code, Outcome::NOT_FOUND);
    link.close(0, b"done");
    task.await.unwrap();
}
