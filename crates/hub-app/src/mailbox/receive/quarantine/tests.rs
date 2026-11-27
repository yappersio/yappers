//! Real encrypted quarantine retries use current keys, shared receive commits and account leases.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::fetch::tests::production::{copies, install, message_copies_at};
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    direct_message::{DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DirectMessageEdit, DirectMessageText},
    limits::ALLOWED_CLOCK_SKEW_MS,
    mailbox::copy::Copy,
    wire::WireVersion,
};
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

/// The fixture peer's edit of its DM 66 (`copies`), dated `edited_at_ms`, as both stores hold it.
fn edit_copies(f: &Fixture, edited_at_ms: u64) -> Vec<CanonicalBytes<Copy, 278762>> {
    let edit = DirectMessageEdit {
        version: WireVersion::new(),
        target: hub_store::dm_id_fixtures::bound_id(f.peer.account(), 66),
        text: DirectMessageText::new("edited".to_owned()).unwrap(),
        ext: Default::default(),
    };
    let body = encode_canonical_body(&edit).unwrap();
    message_copies_at(
        f,
        1,
        67,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        &body,
        edited_at_ms,
    )
}

/// A receiver whose clock the test moves, with the fixture's DM 66 received at 2,000 ms, and the
/// fixture's directory, which must outlive both.
async fn receiver_with_dm(
    f: Fixture,
    clock: &Arc<AtomicU64>,
    coordinator: &FetchCoordinator,
) -> (
    tempfile::TempDir,
    Arc<crate::HubApp>,
    RepositoryFetchReceiver,
) {
    let base = copies(&f, 1);
    let account = f.local.account();
    let device = Arc::new(f.local.device);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let receive_clock = Arc::clone(clock);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        device,
        Vec::new(),
        Arc::new(move || Some(receive_clock.load(Ordering::SeqCst))),
    )
    .unwrap();
    let opportunity = coordinator.begin().unwrap();
    receiver
        .receive(Fixture::stores()[0], base[0].clone(), opportunity.lease())
        .await
        .unwrap();
    (f.directory, app, receiver)
}

/// LOW-1: an honest peer's edit dated six minutes past this device's clock waits in quarantine,
/// as a message dated ahead does, and applies once it is due.
#[tokio::test]
async fn a_mailbox_edit_dated_ahead_waits_until_due_then_applies() {
    let f = Fixture::new();
    let target = hub_store::dm_id_fixtures::bound_id(f.peer.account(), 66);
    install(&f);
    let edit = edit_copies(&f, 2000 + 360_000);
    let account = f.local.account();
    let coordinator = FetchCoordinator::new(account);
    let clock = Arc::new(AtomicU64::new(2000));
    let (_directory, app, mut receiver) = receiver_with_dm(f, &clock, &coordinator).await;
    let opportunity = coordinator.begin().unwrap();
    receiver
        .receive(Fixture::stores()[0], edit[0].clone(), opportunity.lease())
        .await
        .unwrap();
    drop(opportunity);
    let edited = || app.store().message_archive().edit(account, target).unwrap();
    assert!(edited().is_none());
    let due_at = 2000 + 360_000 - ALLOWED_CLOCK_SKEW_MS;
    clock.store(due_at - 1, Ordering::SeqCst);
    let early = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::Due)
        .await
        .unwrap();
    assert_eq!(early.reevaluated, 0);
    assert!(edited().is_none());
    clock.store(due_at, Ordering::SeqCst);
    let due = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::Due)
        .await
        .unwrap();
    assert_eq!(due.reevaluated, 1);
    assert_eq!(edited().unwrap().edited_at_ms(), 2000 + 360_000);
}

/// LOW-1: an edit dated at the end of time can never come due before its copies' deadline: each
/// copy is rejected at once, however often it is fetched, so it never applies or holds a row.
#[tokio::test]
async fn a_mailbox_edit_from_the_far_future_is_rejected_at_once() {
    let f = Fixture::new();
    let target = hub_store::dm_id_fixtures::bound_id(f.peer.account(), 66);
    install(&f);
    let edit = edit_copies(&f, u64::MAX);
    let account = f.local.account();
    let coordinator = FetchCoordinator::new(account);
    let clock = Arc::new(AtomicU64::new(2000));
    let (_directory, app, mut receiver) = receiver_with_dm(f, &clock, &coordinator).await;
    let acks = || {
        Fixture::stores().map(|store| {
            app.store()
                .mailbox()
                .pending_acks(account, store, 64)
                .unwrap()
                .len()
        })
    };
    let before = acks();
    for _ in 0..3 {
        let opportunity = coordinator.begin().unwrap();
        for (store, copy) in Fixture::stores().into_iter().zip(&edit) {
            receiver
                .receive(store, copy.clone(), opportunity.lease())
                .await
                .unwrap();
        }
    }
    // One rejection to acknowledge per store copy, and nothing held.
    assert_eq!(acks(), before.map(|count| count + 1));
    let held = app
        .store()
        .mailbox()
        .quarantine_due_page(account, 2000, None, 64)
        .unwrap();
    assert_eq!(held.scanned, 0);
    clock.store(499_999, Ordering::SeqCst);
    let retried = receiver
        .retry_quarantine(&coordinator, QuarantineTrigger::Due)
        .await
        .unwrap();
    assert_eq!(retried.reevaluated, 0);
    assert!(
        app.store()
            .message_archive()
            .edit(account, target)
            .unwrap()
            .is_none()
    );
}
