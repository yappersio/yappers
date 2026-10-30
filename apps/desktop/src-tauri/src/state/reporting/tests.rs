use super::*;
use hub_store::reporting::Ingress;
#[test]
fn reporting_evidence_distinguishes_matches_differences_and_unavailable_canonical_content() {
    let snapshot = ReportEvidence {
        channel_id: hub_core::ids::RoomChannelId::from_bytes([1; 32]),
        message_id: RoomOperationId::from_bytes([2; 32]),
        author_id: AccountId::from_bytes([3; 32]),
        created_at_ms: 1000,
        text: BoundedString::new("hello".into()).unwrap(),
    };
    assert_eq!(evidence_verdict(&snapshot, None), "notCheckable");
    assert_eq!(
        evidence_verdict(
            &snapshot,
            Some((snapshot.message_id, snapshot.author_id, 1000, "hello"))
        ),
        "matches"
    );
    assert_eq!(
        evidence_verdict(
            &snapshot,
            Some((snapshot.message_id, snapshot.author_id, 1000, "hello world"))
        ),
        "differs"
    );
    let long = "x".repeat(4001);
    let truncated = ReportEvidence {
        text: BoundedString::new("x".repeat(4000)).unwrap(),
        ..snapshot.clone()
    };
    assert_eq!(
        evidence_verdict(
            &truncated,
            Some((snapshot.message_id, snapshot.author_id, 1000, &long))
        ),
        "matches"
    );
    assert_eq!(
        evidence_verdict(
            &snapshot,
            Some((snapshot.message_id, snapshot.author_id, 1000, "edited"))
        ),
        "differs"
    );
    assert_eq!(
        evidence_verdict(
            &snapshot,
            Some((
                snapshot.message_id,
                AccountId::from_bytes([9; 32]),
                1000,
                "hello"
            ))
        ),
        "differs"
    );
    assert_eq!(
        evidence_verdict(
            &snapshot,
            Some((snapshot.message_id, snapshot.author_id, 1001, "hello"))
        ),
        "differs"
    );
}
#[tokio::test]
async fn reporting_forged_target_cannot_open_or_delete_another_authors_message() {
    let dir = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(dir.path())).unwrap();
    state.create_account().await.unwrap();
    let device = state.app.unlock_local_device_platform_user().await.unwrap();
    let key = device.signing_device();
    let uc = state.app.scoped_rooms();
    let at = now_ms().unwrap();
    let room = uc.create_space(key, "Reports", at).unwrap().room_id;
    let channel = uc.create_channel(key, room, "general", at + 1).unwrap();
    let message = uc
        .send_text(key, room, channel, "canonical author", at + 2)
        .unwrap();
    let account = state.app.devices().list_readonly().unwrap().account_id;
    let view = uc.scoped_message_view(key, room, channel, message.operation_id);
    assert_eq!(view.unwrap().unwrap().author_account_id, account);
    let report = key
        .sign_space_report(ReportStatement {
            version: WireVersion::new(),
            room_id: room,
            reporter: account,
            device_id: key.device_id(),
            device_generation: key.generation(),
            author_manifest_id: state
                .app
                .current_manifest_authority(account)
                .unwrap()
                .manifest()
                .manifest_id,
            nonce: [1; 16],
            created_at_ms: at + 3,
            target_kind: 1,
            target_account: Some(AccountId::from_bytes([99; 32])),
            channel_id: Some(channel),
            message_id: Some(message.operation_id),
            reason: 1,
            note: BoundedString::new(String::new()).unwrap(),
            evidence: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
    state
        .app
        .store()
        .admit_private_report(&report, at + 3, Ingress::Relayed)
        .unwrap();
    device.lock();
    let rows = state
        .private_reports(encode_id(room.as_bytes()), None)
        .await
        .unwrap()
        .rows;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].can_open_message);
}
#[test]
fn reporting_input_refuses_unknown_fields_and_noncanonical_ids() {
    assert!(
        serde_json::from_value::<ReportInput>(
            serde_json::json!({"spaceId":"invalid","untrusted":"field"})
        )
        .is_err()
    );
    assert!(
        evidence(ReportEvidenceInput {
            channel_id: "bad".into(),
            message_id: "bad".into(),
            author_id: "bad".into(),
            created_at_ms: 1,
            text: "private".into(),
        })
        .is_err()
    );
}
#[tokio::test]
async fn reporting_private_bridge_round_trips_and_resolves_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(dir.path())).unwrap();
    state.create_account().await.unwrap();
    let device = state.app.unlock_local_device_platform_user().await.unwrap();
    let room = state
        .app
        .scoped_rooms()
        .create_space(device.signing_device(), "Reports", now_ms().unwrap())
        .unwrap()
        .room_id;
    device.lock();
    let space_id = encode_id(room.as_bytes());
    let input = ReportInput {
        space_id: space_id.clone(),
        nonce: "01".repeat(16),
        created_at_ms: now_ms().unwrap(),
        target_kind: 3,
        target_account: None,
        channel_id: None,
        message_id: None,
        reason: 1,
        note: "private note".into(),
        evidence: vec![],
    };
    let receipt = state.submit_private_report(input).await.unwrap();
    assert!(!receipt.received);
    let revision = state.revision.load(std::sync::atomic::Ordering::Acquire);
    let network = state.network.lock().await;
    let facts = state
        .private_report_facts(space_id.clone(), None)
        .await
        .unwrap();
    drop(network);
    assert!(
        facts.rows.is_empty(),
        "a moderator is not notified of their own report"
    );
    let facts_json = serde_json::to_value(&facts).unwrap();
    assert!(!facts_json.to_string().contains("private note"));
    assert!(!facts_json.to_string().contains("evidence"));
    assert_eq!(
        revision,
        state.revision.load(std::sync::atomic::Ordering::Acquire)
    );
    let page = state.private_reports(space_id.clone(), None).await.unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].report_id, receipt.report_id);
    assert_eq!(page.rows[0].note, "private note");
    state
        .resolve_private_report(space_id.clone(), receipt.report_id, ReportState::Resolved)
        .await
        .unwrap();
    assert_eq!(
        state.private_reports(space_id, None).await.unwrap().rows[0].state,
        ReportState::Resolved
    );
}
