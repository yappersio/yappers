//! Recovery setup keeps account admission and can lower page work without weakening defaults.
use super::*;
use crate::mailbox::fetch::{FetchCoordinator, FetchError};

#[test]
fn record_acquisition_keeps_the_original_account_lease_after_setup_owner_drops() {
    let account = AccountId::from_bytes([1; 32]);
    let fetch = FetchCoordinator::new(account);
    let setup = fetch.begin().unwrap();
    let coordinator = AcquisitionCoordinator::new();
    let lease = coordinator.enter_fetch(&setup, account).unwrap();
    let detached = lease.clone();
    drop(lease);
    drop(setup.into_records());
    assert!(matches!(fetch.begin(), Err(FetchError::Busy)));
    assert!(matches!(
        coordinator.enter(account, account),
        Err(AcquisitionError::Busy)
    ));
    drop(detached);
    assert!(fetch.begin().is_ok());
    assert!(coordinator.enter(account, account).is_ok());
}

#[tokio::test]
async fn a_lower_page_limit_returns_durable_pending_and_defers_latest_recheck() {
    let f = Fixture::new();
    let account = f.local.account();
    let store = Arc::new(f.store);
    let source = Source::plain(1, RecordKind::RECOVERY, 3);
    let coordinator = AcquisitionCoordinator::new();
    let request = |resume| {
        let mut r = recovery(account, resume);
        r.family = AcquisitionFamily::Recovery { record_id: None };
        r
    };
    let first = coordinator
        .opportunity_limited(
            Arc::clone(&store),
            request(None),
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(131),
            coordinator.enter(account, account).unwrap(),
            3,
        )
        .await
        .unwrap();
    assert_eq!(first.pages, 3);
    assert!(matches!(first.state, AcquisitionState::Pending));
    let staged = store
        .mailbox()
        .record_progress(account, first.job)
        .unwrap()
        .unwrap();
    assert_eq!(staged.row().next_page, 3);
    assert!(!staged.complete());
    let second = coordinator
        .opportunity_limited(
            store,
            request(Some(first.job)),
            std::slice::from_ref(&source),
            2000,
            &mut Entropy(141),
            coordinator.enter(account, account).unwrap(),
            3,
        )
        .await
        .unwrap();
    assert_eq!(second.job, first.job);
    assert_eq!(second.pages, 1);
    assert!(matches!(second.state, AcquisitionState::Staged));
    assert_eq!(
        *source.calls.lock().unwrap(),
        vec![(None, 0), (Some([7; 32]), 1), (Some([7; 32]), 2), (None, 0)]
    );
}
