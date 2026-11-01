//! Completed custody work must not compete with a running receive opportunity.
use super::*;

#[tokio::test]
async fn a_completed_mailbox_copy_does_not_wait_for_the_receive_lease_on_a_direct_retry() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let delivery = fixture.delivery();
    assert_eq!(delivery.state, OutboxState::Pending);
    let key = hub_store::mailbox::send_intent::SendKey {
        account: delivery.envelope.from_account,
        logical_id: delivery.envelope.delivery_id,
        revision: delivery.envelope.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    };
    let row = fixture
        .app
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap()
        .row;
    assert!(row.hard_complete && row.soft_pending == 0);
    let resources = fixture.app.mailbox_resources.get(key.account).unwrap();
    let held = resources.fetch.begin().unwrap();
    let target = DeliveryMailboxTarget::new(
        &fixture.app,
        key.account,
        fixture.peer.root.account_id(),
        Arc::clone(&fixture.local.device),
    )
    .unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        fixture.app.delivery_retry().maintain_mailbox_copy(
            &endpoint,
            &target,
            &delivery.envelope,
            NOW_MS,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result, crate::delivery_retry::MailboxMaintenance::NotDue);
    assert_eq!(submits.load(Ordering::Acquire), 2);
    drop(held);
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_sender_stopped_after_the_hedge_delay_already_left_its_mailbox_copy() {
    let mut fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();
    {
        let pending = fixture.flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        );
        tokio::pin!(pending);
        tokio::select! {
            _ = tokio::time::sleep(MAILBOX_HEDGE_DELAY + SLACK) => {}
            _ = &mut pending => panic!("the silent direct dials should still be pending"),
        }
    }
    assert_eq!(submitted_at(&submits).len(), 2);
    let delivery = fixture.delivery();
    let key = hub_store::mailbox::send_intent::SendKey {
        account: delivery.envelope.from_account,
        logical_id: delivery.envelope.delivery_id,
        revision: delivery.envelope.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    };
    let before = fixture
        .app
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap();
    assert!(before.row.hard_complete);
    let catalog = fixture.app.mailbox_catalog().unwrap().as_ref().clone();
    let closed = Arc::downgrade(&fixture.app);
    let scratch = tempfile::tempdir().unwrap();
    fixture.app = Arc::new(HubApp::open(Some(scratch.path())).unwrap());
    for _ in 0..8 {
        if closed.upgrade().is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(closed.upgrade().is_none());
    fixture.app = Arc::new(HubApp::open(Some(fixture._directories[0].path())).unwrap());
    fixture.app.configure_mailbox_catalog(catalog).unwrap();
    fixture.app.activate_local_account().unwrap();
    fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;
    let after = fixture
        .app
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap();
    assert_eq!(before.inner, after.inner);
    assert!(after.row.hard_complete);
    assert_eq!(
        submitted_at(&submits).len(),
        2,
        "restart must not put a second pair of copies"
    );
    endpoint.close().await;
}
