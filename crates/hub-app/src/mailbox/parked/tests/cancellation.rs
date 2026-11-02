//! Cancellation of an async waiter cannot release admitted blocking ownership early.

use super::*;

#[tokio::test]
async fn cancelled_waiter_keeps_the_replay_lease_cpu_lane_and_owned_delivery_lock() {
    let f = Fixture::new();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let coordinator = ParkedReplayCoordinator::new(account);
    let delivery = hub_core::ids::DeliveryId::from_bytes([91; 16]);
    let lock = app.delivery_lock(delivery).unwrap();
    let guard = Arc::clone(&lock).lock_owned().await;
    let lease = coordinator
        .enter(crate::mailbox::fetch::tests::admitted(account).lease())
        .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let worker = coordinator.clone();
    let shared = Arc::clone(&app);
    let waiting = tokio::spawn(async move {
        worker
            .blocking(lease, shared, move |_| {
                let _guard = guard;
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .await
    });
    started_rx.await.unwrap();
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    assert!(matches!(
        coordinator.enter(crate::mailbox::fetch::tests::admitted(account).lease()),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(coordinator.cpu.available_permits(), 0);
    assert!(lock.try_lock().is_err());
    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while coordinator.busy.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(lock.try_lock().is_ok());
    assert_eq!(coordinator.cpu.available_permits(), 1);
    assert!(
        coordinator
            .enter(crate::mailbox::fetch::tests::admitted(account).lease())
            .is_ok()
    );
}
