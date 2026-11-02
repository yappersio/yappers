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
