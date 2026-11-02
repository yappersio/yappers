//! Full metadata recovers without resetting a live explicit allowance or resurrecting an expired refund.
use super::*;
fn peer(index: u64) -> AccountId {
    let mut bytes = [0; 32];
    bytes
        .get_mut(..8)
        .unwrap()
        .copy_from_slice(&index.to_be_bytes());
    bytes[31] = 255;
    AccountId::from_bytes(bytes)
}
fn saturate(store: &crate::Store, account: AccountId) {
    let tx = crate::durable_write(&store.database()).unwrap();
    let current = tx
        .open_table(schema::MAILBOX_ACQUISITION_BUDGETS)
        .unwrap()
        .len()
        .unwrap();
    let added = MAX_BUDGET_ROWS - current;
    for index in 0..added {
        let mut row = load(&tx, Some(account), Some(peer(index)), None, 0).unwrap();
        row.bytes = 1;
        put(&tx, &row, 1000).unwrap();
    }
    let mut global = load(&tx, None, None, None, 0).unwrap();
    global.bytes += added;
    put(&tx, &global, 1000).unwrap();
    tx.commit().unwrap();
}
#[test]
fn old_automatic_scopes_make_room_and_late_refunds_cannot_recreate_expired_rows() {
    let (_directory, store) = fixture();
    let (account, _) = ids();
    let mut bytes = [0; 32];
    bytes[31] = 1;
    let old_peer = AccountId::from_bytes(bytes);
    let reserved = store
        .mailbox()
        .reserve_acquisition_bytes(account, old_peer, AcquisitionMode::Automatic, 1000, 262000)
        .unwrap();
    saturate(&store, account);
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            AccountId::from_bytes([241; 32]),
            AcquisitionMode::Automatic,
            DAY_MS + 1000,
            1,
        )
        .unwrap();
    store
        .mailbox()
        .settle_acquisition_bytes(reserved, 1)
        .unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    let table = tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS).unwrap();
    assert!(
        table
            .get(key(Some(account), Some(old_peer), None).as_slice())
            .unwrap()
            .is_none()
    );
    assert!(table.len().unwrap() < MAX_BUDGET_ROWS);
}
#[test]
fn automatic_cleanup_preserves_explicit_budget_until_its_owner_finishes() {
    let (_directory, store) = fixture();
    let (account, remote) = ids();
    let retry = [9; 16];
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            remote,
            AcquisitionMode::ExplicitRetry(retry),
            1000,
            1,
        )
        .unwrap();
    store
        .mailbox()
        .reserve_acquisition_bytes(account, remote, AcquisitionMode::Automatic, 1000, 1)
        .unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    let mut explicit = load(&tx, Some(account), Some(remote), Some(retry), 0).unwrap();
    explicit.bytes = EXPLICIT_AUTHORITY_BYTES;
    put(&tx, &explicit, 1000).unwrap();
    tx.commit().unwrap();
    saturate(&store, account);
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            AccountId::from_bytes([242; 32]),
            AcquisitionMode::Automatic,
            DAY_MS + 1000,
            1,
        )
        .unwrap();
    assert!(matches!(
        store.mailbox().reserve_acquisition_bytes(
            account,
            remote,
            AcquisitionMode::ExplicitRetry(retry),
            DAY_MS + 2000,
            1
        ),
        Err(MailboxError::Capacity(_))
    ));
    store
        .mailbox()
        .finish_acquisition_retry(account, remote, retry)
        .unwrap();
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            remote,
            AcquisitionMode::ExplicitRetry([10; 16]),
            DAY_MS + 3000,
            1,
        )
        .unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    assert!(
        tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)
            .unwrap()
            .get(key(Some(account), Some(remote), Some(retry)).as_slice())
            .unwrap()
            .is_none()
    );
}

#[test]
fn reclaiming_old_usage_does_not_waive_a_snapshot_throttle_across_midnight() {
    let (_directory, store) = fixture();
    let (account, _) = ids();
    let mut bytes = [0; 32];
    bytes[31] = 1;
    let recent = AccountId::from_bytes(bytes);
    store
        .mailbox()
        .reserve_acquisition_bytes(account, recent, AcquisitionMode::Automatic, 1000, 1)
        .unwrap();
    store
        .mailbox()
        .admit_authority_snapshot(
            account,
            recent,
            [1; 32],
            DAY_MS - 5000,
            AcquisitionMode::Automatic,
        )
        .unwrap();
    saturate(&store, account);
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            AccountId::from_bytes([243; 32]),
            AcquisitionMode::Automatic,
            DAY_MS + 1000,
            1,
        )
        .unwrap();
    assert!(matches!(
        store.mailbox().admit_authority_snapshot(
            account,
            recent,
            [2; 32],
            DAY_MS + 2000,
            AcquisitionMode::Automatic
        ),
        Err(MailboxError::PendingAuthority)
    ));
}
