//! Automatic limits survive cancellation/reopen; explicit retries remain separately bounded.
#![allow(clippy::unwrap_used)]
use super::*;

mod explicit;
fn fixture() -> (tempfile::TempDir, crate::Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    (directory, store)
}
fn ids() -> (AccountId, AccountId) {
    (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    )
}
fn usage(
    store: &crate::Store,
    account: Option<AccountId>,
    peer: Option<AccountId>,
    retry: Option<[u8; 16]>,
) -> ClientAcquisitionBudget {
    let tx = crate::durable_write(&store.database()).unwrap();
    load(&tx, account, peer, retry, 0).unwrap()
}
#[test]
fn cancellation_keeps_reservation_across_reopen_and_success_refunds_only_unused_bytes() {
    let (directory, store) = fixture();
    let (account, peer) = ids();
    let _abandoned = store
        .mailbox()
        .reserve_acquisition_bytes(account, peer, AcquisitionMode::Automatic, 1000, 262000)
        .unwrap();
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(usage(&store, Some(account), Some(peer), None).bytes, 262000);
    let next = store
        .mailbox()
        .reserve_acquisition_bytes(account, peer, AcquisitionMode::Automatic, 2000, 262000)
        .unwrap();
    store.mailbox().settle_acquisition_bytes(next, 100).unwrap();
    assert_eq!(usage(&store, Some(account), Some(peer), None).bytes, 262100);
    assert_eq!(usage(&store, None, None, None).bytes, 262100);
}
#[test]
fn full_contact_or_global_budget_cannot_be_reset_by_resume_or_explicit_retry() {
    let (_directory, store) = fixture();
    let (account, peer) = ids();
    let tx = crate::durable_write(&store.database()).unwrap();
    let mut row = load(&tx, Some(account), Some(peer), None, 0).unwrap();
    row.bytes = CONTACT_AUTHORITY_BYTES;
    put(&tx, &row).unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        store.mailbox().reserve_acquisition_bytes(
            account,
            peer,
            AcquisitionMode::Automatic,
            2000,
            1
        ),
        Err(MailboxError::Capacity(_))
    ));
    assert_eq!(usage(&store, None, None, None).bytes, 0);
    let explicit = AcquisitionMode::ExplicitRetry([3; 16]);
    let reserved = store
        .mailbox()
        .reserve_acquisition_bytes(account, peer, explicit, 2000, 100)
        .unwrap();
    store
        .mailbox()
        .settle_acquisition_bytes(reserved, 100)
        .unwrap();
    assert_eq!(
        usage(&store, Some(account), Some(peer), None).bytes,
        CONTACT_AUTHORITY_BYTES
    );
    assert_eq!(
        usage(&store, Some(account), Some(peer), Some([3; 16])).bytes,
        100
    );
    let tx = crate::durable_write(&store.database()).unwrap();
    let mut global = load(&tx, None, None, None, 0).unwrap();
    global.bytes = GLOBAL_AUTHORITY_BYTES;
    put(&tx, &global).unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        store.mailbox().reserve_acquisition_bytes(
            account,
            AccountId::from_bytes([4; 32]),
            AcquisitionMode::Automatic,
            2000,
            1
        ),
        Err(MailboxError::Capacity(_))
    ));
    let _next_day = store
        .mailbox()
        .reserve_acquisition_bytes(account, peer, AcquisitionMode::Automatic, DAY_MS, 1)
        .unwrap();
    assert_eq!(usage(&store, None, None, None).bytes, 1);
    assert!(matches!(
        store.mailbox().reserve_acquisition_bytes(
            account,
            peer,
            AcquisitionMode::Automatic,
            2000,
            1
        ),
        Err(MailboxError::StateChanged)
    ));
}
#[test]
fn snapshot_throttle_is_never_an_authority_floor() {
    let (_directory, store) = fixture();
    let (account, peer) = ids();
    let repo = store.mailbox();
    repo.admit_authority_revision(
        account,
        peer,
        u64::MAX,
        [1; 32],
        1000,
        AcquisitionMode::Automatic,
    )
    .unwrap();
    repo.admit_authority_revision(
        account,
        peer,
        u64::MAX,
        [1; 32],
        1001,
        AcquisitionMode::Automatic,
    )
    .unwrap();
    assert!(matches!(
        repo.admit_authority_revision(
            account,
            peer,
            u64::MAX,
            [2; 32],
            1002,
            AcquisitionMode::Automatic
        ),
        Err(MailboxError::PendingAuthority)
    ));
    assert!(matches!(
        repo.admit_authority_revision(account, peer, 1, [3; 32], 1002, AcquisitionMode::Automatic),
        Err(MailboxError::PendingAuthority)
    ));
    repo.admit_authority_revision(
        account,
        peer,
        1,
        [3; 32],
        61_000,
        AcquisitionMode::Automatic,
    )
    .unwrap();
    repo.admit_authority_revision(
        account,
        peer,
        0,
        [4; 32],
        61_001,
        AcquisitionMode::ExplicitRetry([4; 16]),
    )
    .unwrap();
    repo.admit_authority_revision(
        account,
        peer,
        5,
        [5; 32],
        DAY_MS,
        AcquisitionMode::Automatic,
    )
    .unwrap();
}
