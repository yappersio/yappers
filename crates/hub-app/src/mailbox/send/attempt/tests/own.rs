//! Own attempts preserve exact uncertainty, refuse contact-role confusion and fence cancellation.
#![allow(clippy::indexing_slicing)]
use super::*;
use hub_core::{
    codec::encode_canonical_body,
    ids::DeliveryId,
    mailbox::copy::Wake,
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;
use hub_store::mailbox::{
    send_intent::{CompactSend, materialize_send},
    test_support::{Entropy, evidence, owner_image, owner_service},
};

/// Real current account and author-excluded frozen own copy for transport tests.
pub(crate) fn frozen_own() -> (Fixture, SendKey) {
    let f = Fixture::new();
    let owner = owner_image(&f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let manifest = f.local.manifest();
    let targets = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .filter(|entry| entry.device_id != f.local.device.device_id())
        .cloned()
        .collect::<Vec<_>>();
    let packet = hub_crypto::encrypt_mailbox_packet_for_devices(
        &f.local.device,
        manifest,
        manifest,
        &targets,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([215; 16]),
            delivery_revision: 0,
            packet_seq: 215,
            created_at_ms: 3000,
            expires_at_ms: Some(500_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(
                hub_core::dm_history::DM_SIBLING_COPY_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        hub_core::wire::PacketNonce::from_bytes([217; 24]),
        b"exact own packet",
        &mut Entropy(215),
    )
    .unwrap();
    let draft = CompactSend::own_history(&packet, packet.delivery_id, 1, [216; 32]).unwrap();
    let row = f.store.mailbox().insert_compact_send(&draft).unwrap();
    let row = f
        .store
        .mailbox()
        .prepare_own_send(&f.local.device, draft.key(), row.generation)
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let authority = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        manifest,
        &artifact,
    );
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(CanonicalBytes::from_value(&authority).unwrap()),
        3000,
        Wake::NONE,
    )
    .unwrap();
    f.store
        .mailbox()
        .freeze_send(draft.key(), row.generation, &frozen)
        .unwrap();
    (f, draft.key())
}

#[test]
fn own_and_contact_attempt_roles_cannot_be_interchanged() {
    let (f, key) = frozen_own();
    let service = Fixture::stores()[0];
    assert!(
        PreparedContactAttempt::prepare(
            &f.store,
            &f.local.device,
            key,
            SendWork::Put(service),
            facts(8000),
            10_000
        )
        .is_err()
    );
    let (contact, contact_key) = frozen();
    assert!(
        PreparedOwnAttempt::prepare(
            &contact.store,
            &contact.local.device,
            contact_key,
            SendWork::Put(service),
            facts(8000),
            10_000
        )
        .is_err()
    );
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        PreparedOwnAttempt::prepare(
            &f.store,
            &f.local.device,
            key,
            SendWork::Put(service),
            facts(7999),
            10_000
        )
        .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn interrupted_own_put_resolves_original_copy_and_cancellation_rejects_io() {
    let (f, key) = frozen_own();
    let service = Fixture::stores()[0];
    let attempt = PreparedOwnAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Put(service),
        facts(8000),
        10_000,
    )
    .unwrap();
    let copy = attempt.copy_id();
    assert!(attempt.recheck(&f.store, &f.local.device).is_ok());
    let original = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert!(
        next_work(&original.row, facts(10_000))
            .unwrap()
            .contains(&SendWork::Status(service))
    );
    assert!(
        !next_work(&original.row, facts(10_000))
            .unwrap()
            .contains(&SendWork::Put(service))
    );
    let status = PreparedOwnAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Status(service),
        facts(10_000),
        12_000,
    )
    .unwrap();
    assert_eq!(status.copy_id(), copy);
    let canceled = f
        .store
        .mailbox()
        .transition_send(
            key,
            original.row.generation + 1,
            &crate::mailbox::send::cancel(&f.store.mailbox().load_send(key).unwrap().unwrap().row)
                .unwrap(),
        )
        .unwrap();
    assert_eq!(canceled.inner_hash, original.row.inner_hash);
    assert_eq!(canceled.not_after, original.row.not_after);
    assert!(status.recheck(&f.store, &f.local.device).is_err());
    let late = status
        .observe(&f.store, ContactObservation::Committed, 11_000)
        .unwrap();
    assert_eq!(late.phase, SendPhase::CANCELED);
    assert!(
        late.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .ever_committed
    );
}
