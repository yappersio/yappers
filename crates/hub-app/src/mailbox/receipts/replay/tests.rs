//! Receipt replay stays socket-free and keeps admitted ownership when a waiter is cancelled.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_store::mailbox::test_support::Fixture;
mod startup;

#[tokio::test]
async fn an_empty_explicit_turn_has_no_effect_and_wrong_account_cannot_claim_evidence() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.peer.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let report = ReceiptReplayCoordinator::new(account)
        .opportunity(
            Arc::clone(&app),
            Arc::clone(&device),
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(report.scanned, 0);
    assert_eq!(report.applied, 0);
    assert_eq!(report.settled, 0);
    assert_eq!(report.retained, 0);
    assert!(!report.more);
    assert!(report.issues.is_empty());
    assert!(matches!(
        ReceiptReplayCoordinator::new(peer)
            .opportunity(
                app,
                device,
                &mut crate::mailbox::fetch::tests::admitted(account)
            )
            .await,
        Err(MailboxError::StateChanged)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn cancelled_waiter_does_not_release_a_claim_worker_waiting_for_the_real_writer() {
    let f = Fixture::new();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let coordinator = ReceiptReplayCoordinator::new(account);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder_app = Arc::clone(&app);
    let holder = std::thread::spawn(move || {
        holder_app
            .store()
            .hold_writer_until(&held_tx, &release_rx)
            .unwrap()
    });
    tokio::task::spawn_blocking(move || held_rx.recv().unwrap())
        .await
        .unwrap();
    let worker = coordinator.clone();
    let worker_app = Arc::clone(&app);
    // Exercise the same admitted worker used by opportunity, with an actual
    // write blocked behind the held database writer.
    let pending = tokio::spawn(async move {
        worker
            .blocking(
                worker_app,
                crate::mailbox::fetch::tests::admitted(account).lease(),
                move |app| {
                    app.store().mailbox().set_receipt_preference(
                        account,
                        hub_store::mailbox::receipt_intent::ReceiptPreference::Enabled,
                    )
                },
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while coordinator.cpu.available_permits() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pending.abort();
    assert!(matches!(pending.await, Err(error) if error.is_cancelled()));
    assert!(coordinator.active.load(Ordering::Acquire));
    assert_eq!(coordinator.cpu.available_permits(), 0);
    assert!(matches!(
        coordinator
            .opportunity(
                Arc::clone(&app),
                Arc::clone(&device),
                &mut crate::mailbox::fetch::tests::admitted(account)
            )
            .await,
        Err(MailboxError::StateChanged)
    ));
    release_tx.send(()).unwrap();
    tokio::task::spawn_blocking(move || holder.join().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while coordinator.active.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(coordinator.cpu.available_permits(), 1);
    assert_eq!(
        coordinator
            .opportunity(
                app,
                device,
                &mut crate::mailbox::fetch::tests::admitted(account)
            )
            .await
            .unwrap()
            .scanned,
        0
    );
}
