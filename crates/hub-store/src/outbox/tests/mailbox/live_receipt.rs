//! Real signed live signals share exact current-intent and house outbox commits.
use super::*;
use hub_core::wire::ReceiptStatus;

fn peers(fixture: &mut Fixture) -> (DeviceKeyBundle, DeviceKeyBundle) {
    let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
    let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let mut manifest = test_manifest(fixture.peer, &first, Vec::new());
    let mut entries = manifest.id_body.active_devices.as_slice().to_vec();
    entries.push(ActiveDeviceEntry {
        device_id: second.device_id(),
        device_generation: second.generation(),
        signing_public_key: second.signing_key().public_key(),
        encryption_public_key: second.encryption_key().public_key(),
        iroh_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes(*second.device_id().as_bytes()),
    });
    entries.sort_by_key(|entry| entry.device_id);
    manifest.id_body.active_devices = ActiveDevices::new(entries).unwrap();
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    fixture.peer_manifest = manifest;
    (first, second)
}
fn receipt(
    packet: &PacketEnvelope,
    device: &DeviceKeyBundle,
    seq: u64,
) -> hub_core::receipt::Receipt {
    device
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: packet.delivery_id,
            delivery_revision: packet.delivery_revision,
            packet_id: packet.packet_id,
            sender_account: packet.from_account,
            receiver_account: packet.to_account,
            receiving_device: device.device_id(),
            receiving_device_generation: device.generation(),
            recipient_manifest_id: packet.recipient_manifest_id,
            receipt_seq: seq,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2000,
            ext: Default::default(),
        })
        .unwrap()
}
fn apply(
    store: &Store,
    packet: &PacketEnvelope,
    fixture: &Fixture,
    device: &DeviceKeyBundle,
    seq: u64,
) -> OutboxReceiptApplyOutcome {
    let signed = receipt(packet, device, seq);
    let verified = verify_receipt_for_manifest(&signed, &fixture.peer_manifest).unwrap();
    store
        .outbox()
        .apply_direct_receipt_attempt_with_historical_authority_with_outcome(
            verified,
            &fixture.peer_manifest,
            2000,
        )
        .unwrap()
}
fn key(packet: &PacketEnvelope) -> SendKey {
    SendKey {
        account: packet.from_account,
        logical_id: packet.delivery_id,
        revision: packet.delivery_revision,
        kind: InnerKind::PACKET,
    }
}

#[test]
fn first_signal_retains_one_exact_soft_packet_and_all_targets_release_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut fixture = Fixture::new(&store);
    let (first, second) = peers(&mut fixture);
    let delivery = fixture.author(&store).unwrap();
    let send = key(&delivery.envelope);
    assert!(matches!(
        apply(&store, &delivery.envelope, &fixture, &first, 1),
        OutboxReceiptApplyOutcome::Applied { .. }
    ));
    assert!(store.outbox().get(send.logical_id).unwrap().is_none());
    let saved = store.mailbox().load_send(send).unwrap().unwrap();
    assert_eq!(
        saved.row.progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::DELIVERED
    );
    assert!(saved.row.hard_complete);
    assert_eq!(saved.row.soft_pending, 1);
    assert_eq!(
        saved.artifact,
        Some(encode_canonical_body(&delivery.envelope).unwrap())
    );
    let usage = store.mailbox().send_pool_usage().unwrap();
    assert_eq!(usage.frozen_items, 1);
    apply(&store, &delivery.envelope, &fixture, &first, 1);
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().frozen_bytes,
        usage.frozen_bytes
    );
    apply(&store, &delivery.envelope, &fixture, &second, 2);
    assert_eq!(
        store
            .mailbox()
            .load_send(send)
            .unwrap()
            .unwrap()
            .row
            .soft_pending,
        0
    );
    assert!(
        store
            .mailbox()
            .load_send(send)
            .unwrap()
            .unwrap()
            .artifact
            .is_none()
    );
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}
#[test]
fn soft_packet_becomes_one_frozen_inner_without_a_second_item_charge() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut fixture = Fixture::new(&store);
    let (first, _) = peers(&mut fixture);
    let delivery = fixture.author(&store).unwrap();
    let send = key(&delivery.envelope);
    apply(&store, &delivery.envelope, &fixture, &first, 1);
    let staged = store.mailbox().load_send(send).unwrap().unwrap();
    let tickets = [crate::mailbox::send_intent::tests::fixtures::ticket(
        1, false, 86400,
    )];
    let row = store
        .mailbox()
        .prepare_send(send, staged.row.generation, &tickets)
        .unwrap();
    let bytes = staged.artifact.unwrap();
    let authority = crate::mailbox::send_intent::tests::fixtures::authority(&bytes);
    let frozen = materialize_send(&row, &bytes, Some(authority), 3000, Wake::NONE).unwrap();
    store
        .mailbox()
        .freeze_send(send, row.generation, &frozen)
        .unwrap();
    let saved = store.mailbox().load_send(send).unwrap().unwrap();
    assert!(saved.artifact.is_none());
    assert_eq!(saved.inner.as_deref(), Some(frozen.inner()));
    let usage = store.mailbox().send_pool_usage().unwrap();
    assert_eq!(usage.frozen_items, 1);
    assert_eq!(usage.frozen_bytes, frozen.inner().len() as u64);
}
#[test]
fn disabled_signal_does_not_deliver_or_remove_the_pending_source() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut fixture = Fixture::new(&store);
    let (first, _) = peers(&mut fixture);
    let delivery = fixture.author_with_signals(&store, false).unwrap();
    let send = key(&delivery.envelope);
    let before = store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        apply(&store, &delivery.envelope, &fixture, &first, 1),
        OutboxReceiptApplyOutcome::SignalDisabled { .. }
    ));
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
    assert!(store.outbox().get(send.logical_id).unwrap().is_some());
    assert_eq!(
        store
            .mailbox()
            .load_send(send)
            .unwrap()
            .unwrap()
            .row
            .progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::SENDING
    );
}
#[test]
fn full_optional_pool_preserves_authenticated_delivery_and_history() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut fixture = Fixture::new(&store);
    let (first, _) = peers(&mut fixture);
    set_usage(&store, 0, MAX_SEND_FROZEN_BYTES);
    let delivery = fixture.author(&store).unwrap();
    apply(&store, &delivery.envelope, &fixture, &first, 1);
    let saved = store
        .mailbox()
        .load_send(key(&delivery.envelope))
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.row.progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::DELIVERED
    );
    assert_eq!(saved.row.phase, SendPhase::PROTECTION_INCOMPLETE);
    assert_eq!(saved.row.soft_pending, 0);
    assert!(saved.artifact.is_none());
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().frozen_bytes,
        MAX_SEND_FROZEN_BYTES
    );
    assert_eq!(store.message_archive().history_log().unwrap().1, 1);
}
#[test]
fn an_old_revision_signal_does_not_settle_or_delete_newer_work() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut fixture = Fixture::new(&store);
    let (first, _) = peers(&mut fixture);
    let delivery = fixture.author(&store).unwrap();
    let latest = store
        .outbox()
        .refresh_revision(
            delivery.envelope.delivery_id,
            &mut PatternEntropy(90),
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &fixture.device,
                    &fixture.manifest,
                    &fixture.peer_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 1000,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new(
                            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                        )
                        .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "one atomic message",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                    entropy,
                )
            },
        )
        .unwrap();
    assert!(matches!(
        apply(&store, &delivery.envelope, &fixture, &first, 1),
        OutboxReceiptApplyOutcome::HistoricalSignal { .. }
    ));
    assert_eq!(
        store.outbox().get(latest.envelope.delivery_id).unwrap(),
        Some(latest.clone())
    );
    assert_eq!(
        store
            .mailbox()
            .load_send(key(&latest.envelope))
            .unwrap()
            .unwrap()
            .row
            .progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::SENDING
    );
    assert_eq!(
        store
            .mailbox()
            .load_send(key(&delivery.envelope))
            .unwrap()
            .unwrap()
            .row
            .progress,
        hub_core::mailbox::storage_types::client_send::DeliveryProgress::DELIVERED
    );
}
