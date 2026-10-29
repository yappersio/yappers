//! Real encrypted quarantine retries use current keys, shared receive commits and account leases.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::fetch::tests::production::{copies, install};
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};
use std::sync::{
    Barrier,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[tokio::test]
async fn installed_epoch_keys_replay_preexpiry_ciphertext_after_lifetime_without_renewing_horizons()
{
    let f = Fixture::new();
    install(&f);
    let copies = copies(&f, 2);
    let upgraded = owner_image(&f, 2, 1, 1);
    let account = f.local.account();
    let peer = f.peer.account();
    let services = Fixture::stores();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut events = app.subscribe_state_invalidations();
    let coordinator = FetchCoordinator::new(account);
    let clock = Arc::new(AtomicU64::new(2000));
    let receive_clock = Arc::clone(&clock);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(move || Some(receive_clock.load(Ordering::SeqCst))),
    )
    .unwrap();
    let initial = coordinator.begin().unwrap();
    receiver
        .receive(services[0], copies[0].clone(), initial.lease())
        .await
        .unwrap();
    drop(initial);
    assert!(events.try_recv().is_err());
    assert!(
        app.store()
            .mailbox()
            .pending_acks(account, services[0], 64)
            .unwrap()
            .is_empty()
    );
    let service = owner_service();
    let late = 500_001;
    clock.store(late, Ordering::SeqCst);
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, upgraded, |_| Some(service.public_key()))
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    let report = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::KeysChanged)
        .await
        .unwrap();
    assert_eq!(report.reevaluated, 1);
    assert!(report.bytes <= MAX_FETCH_BYTES);
    assert!(report.scanned <= 64);
    assert_eq!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, late)
            .unwrap()
            .messages
            .len(),
        1
    );
    for service in services {
        assert_eq!(
            app.store()
                .mailbox()
                .pending_acks(account, service, 64)
                .unwrap()
                .len(),
            1
        );
    }
    let receipts = app
        .store()
        .mailbox()
        .receipt_intent_page(account, None, 64)
        .unwrap();
    assert_eq!(receipts.entries.len(), 1);
    assert_eq!(receipts.entries[0].source_not_after, 500_000);
    assert!((late + 5000..=late + 30000).contains(&receipts.entries[0].not_before_ms));
    let mut scopes = Vec::new();
    while let Ok(event) = events.try_recv() {
        assert_eq!(event.account_id, account);
        scopes.extend_from_slice(event.scopes.as_slice());
    }
    assert!(scopes.contains(&crate::StateInvalidationScope::DmHistory));
    assert!(
        scopes.contains(&crate::StateInvalidationScope::Conversation {
            peer_account_id: peer
        })
    );
    let again = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::Due)
        .await
        .unwrap();
    assert_eq!(again.reevaluated, 0);
    assert_eq!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, late)
            .unwrap()
            .messages
            .len(),
        1
    );
}

#[tokio::test]
async fn unavailable_keys_remain_quarantined_without_ack_or_same_due_turn_hot_retry() {
    let f = Fixture::new();
    install(&f);
    let copies = copies(&f, 2);
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let coordinator = FetchCoordinator::new(account);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    app.store()
        .mailbox()
        .quarantine_copy(
            account,
            Fixture::stores()[0],
            &copies[0],
            hub_core::mailbox::storage_types::client_receive::QuarantineState::PENDING_KEYS,
            1,
        )
        .unwrap();
    let first = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::KeysChanged)
        .await
        .unwrap();
    assert_eq!(first.reevaluated, 1);
    let second = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::Due)
        .await
        .unwrap();
    assert_eq!(second.reevaluated, 0);
    assert!(
        app.store()
            .mailbox()
            .pending_acks(account, Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn cancelled_retry_keeps_account_fetch_lease_until_its_blocking_claim_finishes() {
    let f = Fixture::new();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let coordinator = FetchCoordinator::new(account);
    let mut receiver = RepositoryFetchReceiver::new(
        app,
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let first = Arc::new(AtomicBool::new(true));
    receiver.blocking_hook = Some({
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        Arc::new(move || {
            if first.swap(false, Ordering::SeqCst) {
                entered.wait();
                release.wait();
            }
        })
    });
    let worker_coordinator = coordinator.clone();
    let task = tokio::spawn(async move {
        receiver
            .retry_quarantine(&worker_coordinator, QuarantineTrigger::Due)
            .await
    });
    tokio::task::spawn_blocking(move || entered.wait())
        .await
        .unwrap();
    task.abort();
    assert!(matches!(task.await,Err(error) if error.is_cancelled()));
    assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
    tokio::task::spawn_blocking(move || release.wait())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if coordinator.begin().is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}
