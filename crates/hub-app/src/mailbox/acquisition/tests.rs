//! Socket-free sources prove bounded resume, failover, pinning and latest rechecks.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod admission;
pub(crate) mod fixture;
mod recovery_budget;
mod unknown;
use super::*;
use fixture::*;
use hub_core::mailbox::records::RecordKind;
use hub_store::mailbox::test_support::{Entropy, Fixture};

#[tokio::test(start_paused = true)]
async fn a_silent_record_source_cannot_spend_the_healthy_sources_deadline() {
    let f = Fixture::new();
    let account = f.local.account();
    let mut first = Source::plain(1, RecordKind::RECOVERY, 1);
    first.delay = std::time::Duration::from_secs(20);
    let sources = [first, Source::plain(2, RecordKind::RECOVERY, 1)];
    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        AcquisitionCoordinator::new().opportunity(
            Arc::new(f.store),
            recovery(account, None),
            &sources,
            1000,
            &mut Entropy(1),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(result.state, AcquisitionState::Staged));
    assert!(!sources[1].calls.lock().unwrap().is_empty());
    assert_eq!(
        tokio::time::Instant::now() - started,
        super::super::fetch::MAX_FETCH_TIME / 2
    );
}

#[tokio::test]
async fn owner_recovery_resumes_pinned_pages_across_new_coordinator_instances() {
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
            &mut Entropy(1),
        )
        .await
        .unwrap();
    assert_eq!(first.pages, 4);
    assert!(matches!(first.state, AcquisitionState::Pending));
    assert_eq!(
        store
            .mailbox()
            .record_progress(account, first.job)
            .unwrap()
            .unwrap()
            .row()
            .next_page,
        4
    );
    let second = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            recovery(account, Some(first.job)),
            std::slice::from_ref(&source),
            2000,
            &mut Entropy(11),
        )
        .await
        .unwrap();
    assert_eq!(second.pages, 2);
    assert!(matches!(second.state, AcquisitionState::Staged));
    assert!(
        store
            .mailbox()
            .record_progress(account, first.job)
            .unwrap()
            .unwrap()
            .complete()
    );
    assert_eq!(
        *source.calls.lock().unwrap(),
        vec![
            (Some([7; 32]), 0),
            (Some([7; 32]), 1),
            (Some([7; 32]), 2),
            (Some([7; 32]), 3),
            (Some([7; 32]), 4),
            (Some([7; 32]), 5)
        ]
    );
}
#[tokio::test]
async fn source_failure_uses_alternate_without_mixing_candidate_pages() {
    let f = Fixture::new();
    let account = f.local.account();
    let store = Arc::new(f.store);
    let mut first = Source::plain(1, RecordKind::RECOVERY, 1);
    first.fail = true;
    let second = Source::plain(2, RecordKind::RECOVERY, 1);
    let sources = [first, second];
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            recovery(account, None),
            &sources,
            1000,
            &mut Entropy(21),
        )
        .await
        .unwrap();
    assert!(matches!(turn.state, AcquisitionState::Staged));
    assert_eq!(
        store
            .mailbox()
            .record_progress(account, turn.job)
            .unwrap()
            .unwrap()
            .row()
            .store,
        sources[1].store()
    );
    assert_eq!(sources[0].calls.lock().unwrap().len(), 1);
    assert_eq!(sources[1].calls.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn complete_signed_publication_returns_latest_only_after_current_head_recheck() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (source, locator) = publication(&f);
    let store = Arc::new(f.store);
    let request = latest(account, peer, locator, None);
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            request,
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(31),
        )
        .await
        .unwrap();
    let AcquisitionState::Latest(latest) = turn.state else {
        panic!("complete signed latest witness required")
    };
    assert_eq!(latest.authority().account(), peer);
    assert_eq!(*source.calls.lock().unwrap(), vec![(None, 0), (None, 0)]);
    assert!(
        store
            .mailbox()
            .record_progress(account, turn.job)
            .unwrap()
            .unwrap()
            .complete()
    );
}
#[tokio::test]
async fn changed_latest_keeps_ciphertext_without_returning_membership() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (mut source, locator) = publication(&f);
    source.change_latest = true;
    let store = Arc::new(f.store);
    let request = latest(account, peer, locator, None);
    assert!(matches!(
        AcquisitionCoordinator::new()
            .opportunity(
                Arc::clone(&store),
                request,
                std::slice::from_ref(&source),
                1000,
                &mut Entropy(41)
            )
            .await,
        Err(AcquisitionError::Binding)
    ));
    let job = super::run::job_id(
        [9; 16],
        source.store(),
        &source.head.decode().unwrap().record_id,
    );
    assert_eq!(
        store.mailbox().staged_record_page(account, job, 0).unwrap(),
        source.pages[0]
    );
    assert!(
        !store
            .mailbox()
            .record_progress(account, job)
            .unwrap()
            .unwrap()
            .complete()
    );
}

#[tokio::test]
async fn same_verified_plaintext_snapshot_with_different_store_counters_counts_once() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (first, locator) = publication_at(&f, 0);
    let (mut second, _) = publication_at(&f, 1);
    let mut head = second.head.decode().unwrap();
    head.revision = 100;
    second.head = hub_core::codec::CanonicalBytes::from_value(&head).unwrap();
    assert_eq!(
        first.head.decode().unwrap().plaintext_hash,
        second.head.decode().unwrap().plaintext_hash
    );
    assert_ne!(
        first.head.decode().unwrap().digest,
        second.head.decode().unwrap().digest
    );
    let store = Arc::new(f.store);
    let coordinator = AcquisitionCoordinator::new();
    for (source, now) in [(first, 1000), (second, 1001)] {
        let turn = coordinator
            .opportunity(
                Arc::clone(&store),
                latest(account, peer, locator.clone(), None),
                &[source],
                now,
                &mut Entropy(70),
            )
            .await
            .unwrap();
        assert!(matches!(turn.state, AcquisitionState::Latest(_)));
    }
}
#[tokio::test]
async fn source_pin_mismatch_refuses_before_request() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (mut source, locator) = publication(&f);
    source.pin = hub_core::wire::Ed25519PublicKey::from_bytes([99; 32]);
    let request = latest(account, peer, locator, None);
    assert!(matches!(
        AcquisitionCoordinator::new()
            .opportunity(
                Arc::new(f.store),
                request,
                std::slice::from_ref(&source),
                1000,
                &mut Entropy(51)
            )
            .await,
        Err(AcquisitionError::Binding)
    ));
    assert!(source.calls.lock().unwrap().is_empty());
}
#[test]
fn shared_clones_allow_one_contact_and_two_global_fetches_until_last_job_releases() {
    let coordinator = AcquisitionCoordinator::new();
    let clone = coordinator.clone();
    let account = hub_core::ids::AccountId::from_bytes([1; 32]);
    let peer = hub_core::ids::AccountId::from_bytes([2; 32]);
    let first = coordinator.enter(account, peer).unwrap();
    let blocking_job = first.clone();
    drop(first);
    assert!(matches!(
        clone.enter(account, peer),
        Err(AcquisitionError::Busy)
    ));
    let second = clone
        .enter(account, hub_core::ids::AccountId::from_bytes([3; 32]))
        .unwrap();
    assert!(matches!(
        clone.enter(account, hub_core::ids::AccountId::from_bytes([4; 32])),
        Err(AcquisitionError::Busy)
    ));
    drop(blocking_job);
    drop(second);
    assert!(clone.enter(account, peer).is_ok());
}

#[tokio::test(start_paused = true)]
async fn foreground_wait_keeps_original_deadline_and_detached_contact_guard() {
    let coordinator = AcquisitionCoordinator::new();
    let account = hub_core::ids::AccountId::from_bytes([1; 32]);
    let peer = hub_core::ids::AccountId::from_bytes([2; 32]);
    let held = coordinator.enter(account, peer).unwrap();
    let detached = held.clone();
    drop(held);
    let deadline = tokio::time::Instant::now() + super::super::fetch::MAX_FETCH_TIME;
    let waiting = coordinator.enter_until(account, peer, deadline);
    tokio::pin!(waiting);
    std::future::poll_fn(|cx| {
        assert!(waiting.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    drop(detached);
    let admitted = waiting.await.unwrap();
    assert_eq!(admitted.deadline, deadline);
    assert!(matches!(
        coordinator.enter_until(account, peer, deadline).await,
        Err(AcquisitionError::Transport(
            hub_net::protocols::mailbox::ClientError::Timeout
        ))
    ));
    drop(admitted);
    assert!(coordinator.enter(account, peer).is_ok());
}

#[tokio::test(start_paused = true)]
async fn server_contention_retries_after_its_delay_without_resetting_the_turn() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (mut source, locator) = publication(&f);
    source.retry_later = 1;
    let started = tokio::time::Instant::now();
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::new(f.store),
            latest(account, peer, locator, None),
            std::slice::from_ref(&source),
            1000,
            &mut Entropy(80),
        )
        .await
        .unwrap();
    assert!(matches!(turn.state, AcquisitionState::Latest(_)));
    assert_eq!(turn.pages, 2);
    assert_eq!(source.calls.lock().unwrap().len(), 3);
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn repeated_server_contention_preserves_the_alternate_sources_request_allowance() {
    let f = Fixture::new();
    let account = f.local.account();
    let mut first = Source::plain(1, RecordKind::RECOVERY, 1);
    first.retry_later = usize::MAX;
    let sources = [first, Source::plain(2, RecordKind::RECOVERY, 1)];
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::new(f.store),
            recovery(account, None),
            &sources,
            1000,
            &mut Entropy(90),
        )
        .await
        .unwrap();
    assert!(matches!(turn.state, AcquisitionState::Staged));
    assert_eq!(sources[0].calls.lock().unwrap().len(), 2);
    assert_eq!(sources[1].calls.lock().unwrap().len(), 1);
    assert_eq!(turn.pages, 1);
}
