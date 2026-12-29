//! Fair offline work excludes expired evidence and survives malformed rows.
use super::*;
#[test]
fn fair_cursor_passes_held_and_malformed_rows_without_losing_later_valid_work() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let account = f.local.account();
    let store = Fixture::stores()[0];
    f.store
        .mailbox()
        .try_stage_control(account, store, &copy, 1100)
        .unwrap();
    let real_key = control_key(
        account,
        store,
        copy.decode().unwrap().header.decode().unwrap().copy_id,
    );
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let value = tx
        .open_table(schema::MAILBOX_CONTROL_JOBS)
        .unwrap()
        .get(real_key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    let mut held = decode_canonical_body::<ClientControlJob>(&value).unwrap();
    held.state = ClientControlState::VERIFIED;
    held.store = StoreId::from_bytes([0; 16]);
    for index in 0_u32..130 {
        let mut id = [0; 32];
        id[28..].copy_from_slice(&index.to_be_bytes());
        held.copy_id = CopyId::from_bytes(id);
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)
            .unwrap()
            .insert(
                control_key(account, held.store, held.copy_id).as_slice(),
                encode_canonical_body(&held).unwrap().as_slice(),
            )
            .unwrap();
    }
    let malformed = control_key(
        account,
        StoreId::from_bytes([0; 16]),
        CopyId::from_bytes([254; 32]),
    );
    tx.open_table(schema::MAILBOX_CONTROL_JOBS)
        .unwrap()
        .insert(malformed.as_slice(), &[255][..])
        .unwrap();
    tx.commit().unwrap();
    let mut found = 0;
    let mut issues = 0;
    for _ in 0..4 {
        let page = f
            .store
            .mailbox()
            .claim_control_due(account, 1100, 64)
            .unwrap();
        found += page.jobs.len();
        issues += page.issues.len();
    }
    assert_eq!(found, 1);
    assert_eq!(issues, 1);
}

#[test]
fn expired_control_never_claims_authority_work_or_earns_an_ack() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let header = copy.decode().unwrap().header.decode().unwrap();
    let account = f.local.account();
    let store = Fixture::stores()[0];
    f.store
        .mailbox()
        .try_stage_control(account, store, &copy, 1100)
        .unwrap();
    for _ in 0..2 {
        assert!(
            f.store
                .mailbox()
                .claim_control_due(account, header.not_after, 64)
                .unwrap()
                .jobs
                .is_empty()
        );
    }
    assert!(
        f.store
            .mailbox()
            .held_disposition(account, store, header.copy_id)
            .unwrap()
            .is_none()
    );
    let read = f.store.database().begin_read().unwrap();
    let value = read
        .open_table(schema::MAILBOX_CONTROL_JOBS)
        .unwrap()
        .get(control_key(account, store, header.copy_id).as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    assert!(
        decode_canonical_body::<ClientControlJob>(&value)
            .unwrap()
            .state
            == ClientControlState::REJECTED
    );
}

#[test]
fn a_future_staged_control_reports_the_exact_snapshot_retry_instead_of_going_idle() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let account = f.local.account();
    let repo = f.store.mailbox();
    repo.admit_authority_snapshot(
        account,
        request.sender,
        [1; 32],
        1000,
        crate::mailbox::acquisition::AcquisitionMode::Automatic,
    )
    .unwrap();
    repo.try_stage_control(account, Fixture::stores()[0], &copy, 1100)
        .unwrap();
    let first = repo.claim_control_due(account, 1100, 64).unwrap();
    assert_eq!(first.jobs.len(), 1);
    assert_eq!(first.jobs[0].retry_at_ms, 61_000);
    let future = repo.claim_control_due(account, 31_100, 64).unwrap();
    assert!(future.jobs.is_empty());
    assert!(!future.more);
    assert_eq!(future.retry_at_ms, Some(61_000));
    assert_eq!(
        repo.claim_control_due(account, 61_000, 64)
            .unwrap()
            .jobs
            .len(),
        1
    );
}

#[test]
fn claim_commits_only_when_a_row_or_cursor_changes_and_changes_survive_reopen() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let _ = crate::take_durable_commits_for_test();
    assert!(
        f.store
            .mailbox()
            .claim_control_due(account, 1100, 64)
            .unwrap()
            .jobs
            .is_empty()
    );
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    assert!(
        f.store
            .mailbox()
            .claim_control_due(account, 1100, 64)
            .unwrap()
            .jobs
            .is_empty()
    );
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    f.store
        .mailbox()
        .try_stage_control(account, store, &copy, 1100)
        .unwrap();
    let _ = crate::take_durable_commits_for_test();
    assert_eq!(
        f.store
            .mailbox()
            .claim_control_due(account, 1100, 64)
            .unwrap()
            .jobs
            .len(),
        1
    );
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    let _ = crate::take_durable_commits_for_test();
    assert!(
        f.store
            .mailbox()
            .claim_control_due(account, 1100, 64)
            .unwrap()
            .jobs
            .is_empty()
    );
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let Fixture {
        store: owned,
        directory,
        ..
    } = f;
    drop(owned);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .mailbox()
            .claim_control_due(account, 31_100, 64)
            .unwrap()
            .jobs
            .len(),
        1
    );
}

#[test]
fn request_cleanup_commits_only_when_it_removes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let _ = crate::take_durable_commits_for_test();
    let empty = store
        .mailbox()
        .cleanup_request_events(account, 1000, RequestCleanupCursor::default())
        .unwrap();
    assert_eq!(empty.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let row = hub_core::mailbox::storage_types::client_ticket::ClientControlSemanticRow {
        account,
        peer: AccountId::from_bytes([2; 32]),
        kind: ClientControlKind::TICKET_EXCHANGE,
        logical: [9; 16],
        body: BoundedBytes::new(vec![1]).unwrap(),
        identity: [4; 32],
        not_after: 1000,
        handled: false,
        ext: Default::default(),
    };
    let key = crate::mailbox::requests::semantic::key(&row);
    let tx = crate::durable_write(&store.database()).unwrap();
    crate::mailbox::control::persistence::put(
        &tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row).unwrap(),
    )
    .unwrap();
    tx.commit().unwrap();
    let _ = crate::take_durable_commits_for_test();
    let kept = store
        .mailbox()
        .cleanup_request_events(account, 999, RequestCleanupCursor::default())
        .unwrap();
    assert_eq!(kept.scanned, 1);
    assert_eq!(kept.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let _ = crate::take_durable_commits_for_test();
    let again = store
        .mailbox()
        .cleanup_request_events(account, 999, RequestCleanupCursor::default())
        .unwrap();
    assert_eq!(again.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let _ = crate::take_durable_commits_for_test();
    let removed = store
        .mailbox()
        .cleanup_request_events(account, 1000, RequestCleanupCursor::default())
        .unwrap();
    assert_eq!(removed.removed, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(store);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let after = reopened
        .mailbox()
        .cleanup_request_events(account, 1000, RequestCleanupCursor::default())
        .unwrap();
    assert_eq!(after.scanned, 0);
    assert_eq!(after.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}
