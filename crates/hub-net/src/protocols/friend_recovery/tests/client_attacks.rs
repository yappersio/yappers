//! Unsolicited, truncated and over-budget history is never returned to installation.
use super::*;
use hub_core::friend_recovery::RecoveryReadPage;

fn frames(f: &Fixture) -> Vec<FriendRecoveryFrame> {
    let FriendRecoveryResponse::History {
        snapshot,
        mut pages,
    } = FriendRecoveryResponse::from_history(f.snapshot.clone(), &f.operations, 1).unwrap()
    else {
        unreachable!()
    };
    let mut frames = vec![frame(FriendRecoveryKind::SNAPSHOT, [1; 16], snapshot.as_ref()).unwrap()];
    while let Some(page) = pages.next_page().unwrap() {
        frames.push(frame(FriendRecoveryKind::PAGE, [1; 16], &page).unwrap());
    }
    frames
}
async fn read(
    f: &Fixture,
    frames: Vec<FriendRecoveryFrame>,
    maximum: usize,
) -> Result<FetchedRecoveryClosure, RecoveryReadError> {
    let (link, server) = pair().await;
    let task = tokio::spawn(async move {
        let (mut send, mut recv) = server.accept_bi_controlled().await.unwrap();
        let deadline = framing::deadline().unwrap();
        let mut budget = crate::AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
        framing::read(&mut recv, deadline, &mut budget, None)
            .await
            .unwrap();
        framing::require_end(&mut recv, deadline.hard_deadline())
            .await
            .unwrap();
        let mut budget = crate::AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
        for frame in frames {
            if framing::write(&mut send, &frame, deadline, &mut budget)
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = send.shutdown().await;
    });
    let result = FriendRecoveryClient::new()
        .with_response_byte_limit(maximum)
        .fetch_on_link(endpoint(71), Arc::clone(&link), &f.request())
        .await;
    task.await.unwrap();
    link.close(0, b"done");
    result
}
#[tokio::test]
async fn each_outcome_and_a_future_code_is_terminal_without_a_positive_history() {
    let f = Fixture::new();
    for code in [1, 2, 3, 4, 99] {
        let outcome = FriendRecoveryOutcome {
            code: Outcome::from_code(code).unwrap(),
            unsupported_kind: if code == 4 {
                FriendRecoveryKind::READ
            } else {
                FriendRecoveryKind::NONE
            },
            ext: Default::default(),
        };
        let result = read(
            &f,
            vec![frame(FriendRecoveryKind::OUTCOME, [1; 16], &outcome).unwrap()],
            MAX_FRIEND_RECOVERY_BYTES,
        )
        .await;
        if code == 1 {
            assert!(matches!(result, Err(RecoveryReadError::HistoryNotFound)));
        } else {
            assert!(matches!(result, Err(RecoveryReadError::Unavailable)));
        }
    }
}
#[tokio::test]
async fn unsolicited_kind_or_echo_mismatch_is_invalid_for_this_read() {
    let f = Fixture::new();
    let original = frames(&f);
    let mut wrong = original.first().unwrap().clone();
    wrong.request_id = [9; 16];
    let unknown = FriendRecoveryFrame {
        kind: FriendRecoveryKind::from_code(131).unwrap(),
        request_id: [1; 16],
        payload: BoundedBytes::new(vec![]).unwrap(),
        ext: Default::default(),
    };
    for first in [
        wrong,
        original.get(1).unwrap().clone(),
        unknown,
        frame(FriendRecoveryKind::READ, [1; 16], &f.request()).unwrap(),
    ] {
        assert!(matches!(
            read(&f, vec![first], MAX_FRIEND_RECOVERY_BYTES).await,
            Err(RecoveryReadError::InvalidHistory)
        ));
    }
}
#[tokio::test]
async fn extra_frame_truncation_and_snapshot_only_are_incomplete() {
    let f = Fixture::new();
    let original = frames(&f);
    let mut extra = original.clone();
    extra.push(original.last().unwrap().clone());
    assert!(matches!(
        read(&f, extra, MAX_FRIEND_RECOVERY_BYTES).await,
        Err(RecoveryReadError::Incomplete)
    ));
    assert!(matches!(
        read(
            &f,
            vec![original.first().unwrap().clone()],
            MAX_FRIEND_RECOVERY_BYTES
        )
        .await,
        Err(RecoveryReadError::Incomplete)
    ));
    assert!(matches!(
        read(&f, vec![], MAX_FRIEND_RECOVERY_BYTES).await,
        Err(RecoveryReadError::Incomplete)
    ));
}
#[tokio::test]
async fn envelope_count_commitment_and_aggregate_wire_budget_are_independently_checked() {
    let f = Fixture::new();
    let original = frames(&f);
    let mut page: RecoveryReadPage =
        decode_canonical_body(original.get(1).unwrap().payload.as_slice()).unwrap();
    page.envelopes = BoundedVec::new(f.operations.clone()).unwrap();
    page.complete = true;
    page.next_cursor = None;
    let over = vec![
        original.first().unwrap().clone(),
        frame(FriendRecoveryKind::PAGE, [1; 16], &page).unwrap(),
    ];
    assert!(matches!(
        read(&f, over, MAX_FRIEND_RECOVERY_BYTES).await,
        Err(RecoveryReadError::Limit)
    ));
    let mut changed = original.clone();
    let mut page: RecoveryReadPage =
        decode_canonical_body(changed.get(1).unwrap().payload.as_slice()).unwrap();
    page.commitment.aggregate_closure_byte_count += 1;
    changed.get_mut(1).unwrap().payload =
        BoundedBytes::new(encode_canonical_body(&page).unwrap()).unwrap();
    assert!(matches!(
        read(&f, changed, MAX_FRIEND_RECOVERY_BYTES).await,
        Err(RecoveryReadError::SnapshotChanged)
    ));
    assert!(matches!(
        read(&f, original, 32).await,
        Err(RecoveryReadError::Limit)
    ));
}

#[tokio::test]
async fn local_invalid_proof_is_rejected_without_opening_a_stream() {
    let f = Fixture::new();
    let (link, _server) = pair().await;
    let mut request = f.request();
    request.root_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
    assert!(matches!(
        FriendRecoveryClient::new()
            .fetch_on_link(endpoint(71), Arc::clone(&link), &request)
            .await,
        Err(RecoveryReadError::InvalidHistory)
    ));
    link.close(0, b"done");
}

#[tokio::test]
async fn critical_outcome_envelope_never_becomes_a_known_not_found() {
    let f = Fixture::new();
    let mut reply = frame(
        FriendRecoveryKind::OUTCOME,
        [1; 16],
        &FriendRecoveryOutcome {
            code: Outcome::NOT_FOUND,
            unsupported_kind: FriendRecoveryKind::NONE,
            ext: Default::default(),
        },
    )
    .unwrap();
    reply.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
    assert!(matches!(
        read(&f, vec![reply], MAX_FRIEND_RECOVERY_BYTES).await,
        Err(RecoveryReadError::Unavailable)
    ));
}

/// A history larger than one read may hold is refused from the snapshot's declared size, before
/// any page is read, instead of failing after a long transfer.
#[tokio::test]
async fn a_declared_history_over_the_read_limit_is_refused_before_any_page() {
    let f = Fixture::new();
    let original = frames(&f);
    let snapshot_bytes = hub_core::codec::encode_wire_frame(original.first().unwrap())
        .unwrap()
        .len();
    let started = std::time::Instant::now();
    let result = read(&f, original.clone(), snapshot_bytes + 1).await;
    assert!(
        matches!(
            result,
            Err(RecoveryReadError::HistoryTooLarge { declared, limit: 1 }) if declared > 1
        ),
        "{:?}",
        result.err()
    );

    // A hostile friend declaring a huge history: refused at once, nothing retained.
    let mut snapshot: RecoveryReadSnapshot =
        decode_canonical_body(original.first().unwrap().payload.as_slice()).unwrap();
    // Over this read's limit, within what the commitment's shape admits (512 MB).
    let declared = MAX_FRIEND_RECOVERY_BYTES as u32 * 4;
    snapshot.commitment.aggregate_closure_byte_count = declared;
    let lying = vec![frame(FriendRecoveryKind::SNAPSHOT, [1; 16], &snapshot).unwrap()];
    let result = read(&f, lying, MAX_FRIEND_RECOVERY_BYTES).await;
    assert!(
        matches!(
            result,
            Err(RecoveryReadError::HistoryTooLarge { declared, .. }) if declared == u64::from(MAX_FRIEND_RECOVERY_BYTES as u32 * 4)
        ),
        "{:?}",
        result.err()
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

/// What one friend read may make a restoring device hold stays one authority-exchange direction.
#[test]
fn one_friend_read_retains_at_most_sixty_four_mebibytes() {
    assert_eq!(MAX_FRIEND_RECOVERY_BYTES, 64 * 1024 * 1024);
    assert_eq!(
        FriendRecoveryClient::new()
            .with_response_byte_limit(usize::MAX)
            .response_limit,
        MAX_FRIEND_RECOVERY_BYTES
    );
}
