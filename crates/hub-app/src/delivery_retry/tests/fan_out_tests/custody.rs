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
        fixture
            .app
            .delivery_retry()
            .maintain_mailbox_copy(&endpoint, &target, &delivery, NOW_MS),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result, crate::delivery_retry::MailboxMaintenance::NotDue);
    assert_eq!(submits.load(Ordering::Acquire), 2);
    drop(held);
    endpoint.close().await;
}
