//! Dial admission remains bound to its application owner and exact account/contact.
#![allow(clippy::unwrap_used)]
use super::*;

#[tokio::test]
async fn a_foreign_coordinator_cannot_reuse_an_admitted_contact() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (source, locator) = publication(&f);
    let owner = AcquisitionCoordinator::new();
    let lease = owner.enter(account, peer).unwrap();
    let result = AcquisitionCoordinator::new()
        .opportunity_admitted(
            Arc::new(f.store),
            latest(account, peer, locator, None),
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(10),
            lease,
        )
        .await;
    assert!(matches!(result, Err(AcquisitionError::Binding)));
    assert!(source.calls.lock().unwrap().is_empty());
    assert!(owner.enter(account, peer).is_ok());
}

#[tokio::test]
async fn an_admitted_contact_cannot_be_retargeted_after_setup() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (source, locator) = publication(&f);
    let owner = AcquisitionCoordinator::new();
    let lease = owner.enter(account, peer).unwrap();
    let other = AccountId::from_bytes([99; 32]);
    let result = owner
        .opportunity_admitted(
            Arc::new(f.store),
            latest(account, other, locator, None),
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(20),
            lease,
        )
        .await;
    assert!(matches!(result, Err(AcquisitionError::Binding)));
    assert!(source.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn restart_rediscovers_a_candidate_without_an_ephemeral_resume_handle() {
    let f = Fixture::new();
    let account = f.local.account();
    let store = Arc::new(f.store);
    let source = Source::plain(1, RecordKind::RECOVERY, 6);
    let first = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            recovery(account, None),
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(30),
        )
        .await
        .unwrap();
    assert!(matches!(first.state, AcquisitionState::Pending));
    let second = AcquisitionCoordinator::new()
        .opportunity(
            store,
            recovery(account, None),
            std::slice::from_ref(&source),
            2000,
            &mut Entropy(40),
        )
        .await
        .unwrap();
    assert_eq!(first.job, second.job);
    assert_eq!(second.pages, 3);
    assert!(matches!(second.state, AcquisitionState::Staged));
    assert_eq!(
        *source.calls.lock().unwrap(),
        vec![
            (Some([7; 32]), 0),
            (Some([7; 32]), 1),
            (Some([7; 32]), 2),
            (Some([7; 32]), 3),
            (Some([7; 32]), 0),
            (Some([7; 32]), 4),
            (Some([7; 32]), 5),
        ]
    );
}
