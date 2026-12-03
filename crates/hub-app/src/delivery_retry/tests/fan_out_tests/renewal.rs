//! MBX-3: a pending direct message past its mailbox copy deadline gets one new carrier.
use super::*;
use hub_core::mailbox::{ids::CopyId, storage_types::client_send::SendPhase};
use hub_store::mailbox::send_intent::SendKey;

fn send_key(envelope: &PacketEnvelope) -> SendKey {
    SendKey {
        account: envelope.from_account,
        logical_id: envelope.delivery_id,
        revision: envelope.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    }
}

/// The frozen deadline, copy identity and exact Inner digest of one materialized copy.
fn copy_state(app: &HubApp, key: SendKey) -> (u64, CopyId, [u8; 32]) {
    let intent = app.store().mailbox().load_send(key).unwrap().unwrap();
    let destination = intent
        .row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    let header = destination.header.unwrap().decode().unwrap();
    (
        intent.row.not_after.unwrap(),
        header.copy_id,
        intent.row.inner_hash.unwrap(),
    )
}

#[tokio::test(start_paused = true)]
async fn an_expired_pending_copy_is_renewed_with_a_new_identity_and_later_deadline() {
    let fixture = FanOutFixture::new(111);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (first_deadline, first_copy, first_inner_hash) = copy_state(&fixture.app, first_key);
    let first_submissions = submits.load(Ordering::Acquire);
    assert!(first_submissions > 0, "the first copy reached the mailbox");

    // Past both the copy deadline and its retirement horizon.
    let renewal_at = first_deadline.saturating_add(31 * 24 * 60 * 60 * 1000);
    fixture
        .app
        .store()
        .mailbox()
        .retire_sends(fixture.local.root.account_id(), renewal_at)
        .unwrap();
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(first_key)
            .unwrap()
            .is_some(),
        "a pending outbox row keeps its compact intent past the copy horizon"
    );
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(renewal_at, 100, true),
        )
        .await;

    let renewed = fixture.delivery();
    assert_eq!(renewed.envelope.delivery_id, first.envelope.delivery_id);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1,
        "the new carrier has a fresh transport identity"
    );
    let second_key = send_key(&renewed.envelope);
    let (second_deadline, second_copy, second_inner_hash) = copy_state(&fixture.app, second_key);
    assert!(
        second_deadline > first_deadline,
        "the renewed copy has a later not_after"
    );
    assert_ne!(second_copy, first_copy, "the renewed copy has a new CopyId");
    assert_ne!(
        second_inner_hash, first_inner_hash,
        "the new carrier freezes its own Inner deadline"
    );
    assert!(submits.load(Ordering::Acquire) > first_submissions);
    let second_intent = fixture
        .app
        .store()
        .mailbox()
        .load_send(second_key)
        .unwrap()
        .unwrap();
    assert!(
        second_intent.inner.is_none(),
        "the committed copy released its frozen material"
    );

    let retired = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert_eq!(retired.row.phase, SendPhase::CANCELED);
    assert!(
        retired.inner.is_none(),
        "the old copy kept no live material"
    );
    endpoint.close().await;
}

/// CLK-A8: a copy frozen while the clock ran ahead carries a deadline no mailbox admits once the
/// clock is set back; the pending message gets a new carrier at the corrected time instead of
/// waiting, unsent, for the wrong time to come round. Nothing of it is lost.
#[tokio::test(start_paused = true)]
async fn a_copy_frozen_on_a_clock_ahead_is_renewed_once_the_clock_is_set_back() {
    let fixture = FanOutFixture::new(113);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    // The clock runs a week ahead as the copy freezes.
    let ahead = NOW_MS + 7 * 24 * 60 * 60 * 1000;
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(ahead, 100, true),
        )
        .await;
    let first = fixture.delivery();
    let (first_deadline, first_copy, _) = copy_state(&fixture.app, send_key(&first.envelope));

    // Set back, the copy's deadline lies past anything this device could freeze now.
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let renewed = fixture.delivery();
    assert_eq!(renewed.envelope.delivery_id, first.envelope.delivery_id);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1
    );
    let (second_deadline, second_copy, _) = copy_state(&fixture.app, send_key(&renewed.envelope));
    assert!(
        second_deadline < first_deadline,
        "frozen at the corrected time"
    );
    assert_ne!(second_copy, first_copy);
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_received_receipt_stops_renewal() {
    let fixture = FanOutFixture::new(112);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, _, _) = copy_state(&fixture.app, first_key);

    let receipt = fixture.receipts.values().next().unwrap().clone();
    assert!(matches!(
        fixture
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&receipt, NOW_MS)
            .unwrap(),
        OutboxReceiptApplyOutcome::Applied { .. }
    ));
    assert_eq!(fixture.state(), OutboxState::Delivered);
    let submissions = submits.load(Ordering::Acquire);

    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(deadline.saturating_add(1), 100, true),
        )
        .await;

    assert_eq!(fixture.state(), OutboxState::Delivered);
    assert_eq!(submits.load(Ordering::Acquire), submissions);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: first.envelope.delivery_revision.saturating_add(1),
                ..first_key
            })
            .unwrap()
            .is_none(),
        "no new carrier exists after the receipt"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_removed_friend_gets_no_renewal() {
    let fixture = FanOutFixture::new(113);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, first_copy, _) = copy_state(&fixture.app, first_key);

    fixture
        .app
        .friend_private_decisions()
        .remove_friend(
            &fixture.local.device,
            fixture.peer.root.account_id(),
            NOW_MS + 1,
        )
        .unwrap();
    assert!(
        !crate::delivery_retry::contact_is_accepted(
            &fixture.app,
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
        )
        .unwrap()
    );

    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(deadline.saturating_add(1), 100, true),
        )
        .await;

    let unchanged = fixture.delivery();
    assert_eq!(
        unchanged.envelope.delivery_revision,
        first.envelope.delivery_revision
    );
    let (_, copy, _) = copy_state(&fixture.app, first_key);
    assert_eq!(copy, first_copy);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: first.envelope.delivery_revision.saturating_add(1),
                ..first_key
            })
            .unwrap()
            .is_none(),
        "no new carrier exists after the removal"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_message_own_expiry_stops_renewal() {
    let fixture = FanOutFixture::new(115);
    let expiring = fixture
        .app
        .friend_packet_authoring()
        .enqueue_expiring(
            fixture.local.device.as_ref(),
            fixture
                .app
                .current_manifest_authority(fixture.local.root.account_id())
                .unwrap(),
            fixture.peer.root.account_id(),
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"expiring direct message",
            3_000,
            4_000,
            &mut PatternEntropy(173),
        )
        .unwrap();
    let expiring_id = expiring.envelope.delivery_id;
    let expiring_key = send_key(&expiring.envelope);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let (deadline, copy, _) = copy_state(&fixture.app, expiring_key);
    assert_eq!(deadline, 4_000, "the message's own expiry caps the copy");

    fixture
        .app
        .store()
        .mailbox()
        .retire_sends(fixture.local.root.account_id(), 4_001)
        .unwrap();
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(4_001, 100, true),
        )
        .await;

    let unchanged = fixture
        .app
        .store()
        .outbox()
        .get(expiring_id)
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.envelope.delivery_revision, 0);
    let (_, kept_copy, _) = copy_state(&fixture.app, expiring_key);
    assert_eq!(kept_copy, copy);
    assert!(
        fixture
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                revision: 1,
                ..expiring_key
            })
            .unwrap()
            .is_none(),
        "an expired message gets no new carrier"
    );
    endpoint.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_continues_the_persisted_renewal_without_another_carrier() {
    let mut fixture = FanOutFixture::new(114);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(AtomicUsize::new(0));
    fixture
        .flush(&endpoint, offline_dials(), Arc::clone(&submits))
        .await;
    let first = fixture.delivery();
    let first_key = send_key(&first.envelope);
    let (deadline, _, _) = copy_state(&fixture.app, first_key);
    let renewal_at = deadline.saturating_add(1);

    // The renewal commit persists even when its copy cannot be stored yet.
    fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            Arc::new(|| Box::pin(async { false })),
            DeliveryRetryBatch::route(renewal_at, 100, true),
            Some(true),
        )
        .await;
    let renewed = fixture.delivery();
    let renewed_key = send_key(&renewed.envelope);
    let (renewed_deadline, renewed_copy, renewed_inner_hash) =
        copy_state(&fixture.app, renewed_key);
    assert_eq!(
        renewed.envelope.delivery_revision,
        first.envelope.delivery_revision + 1
    );
    let renewed_intent = fixture
        .app
        .store()
        .mailbox()
        .load_send(renewed_key)
        .unwrap()
        .unwrap();
    assert!(
        renewed_intent.inner.is_some(),
        "one new carrier waits for its first Put"
    );
    let retired = fixture
        .app
        .store()
        .mailbox()
        .load_send(first_key)
        .unwrap()
        .unwrap();
    assert_eq!(retired.row.phase, SendPhase::CANCELED);
    assert!(retired.inner.is_none());
    let submissions = submits.load(Ordering::Acquire);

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
    fixture.app = Arc::new(HubApp::open(Some(fixture._directories[0].path())).unwrap());
    fixture.app.configure_mailbox_catalog(catalog).unwrap();
    fixture.app.activate_local_account().unwrap();

    let resumed_at = renewal_at.saturating_add(31_000);
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(resumed_at, 100, true),
        )
        .await;

    let continued = fixture.delivery();
    assert_eq!(
        send_key(&continued.envelope),
        renewed_key,
        "the restart continues the persisted carrier"
    );
    assert_eq!(
        copy_state(&fixture.app, renewed_key),
        (renewed_deadline, renewed_copy, renewed_inner_hash)
    );
    assert!(submits.load(Ordering::Acquire) > submissions);

    let stored = submits.load(Ordering::Acquire);
    fixture
        .flush_batch(
            &endpoint,
            offline_dials(),
            Arc::clone(&submits),
            DeliveryRetryBatch::route(resumed_at, 100, true),
        )
        .await;
    assert_eq!(
        submits.load(Ordering::Acquire),
        stored,
        "a stored renewed copy is not put again"
    );
    endpoint.close().await;
}
