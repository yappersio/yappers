//! Current publication freezes one sealed own artifact once, preserving author exclusion and expiry.
use super::*;
use hub_core::{
    ids::DeliveryId,
    mailbox::copy::{Inner, InnerKind, Wake},
    wire::{ContentType, PacketKind, PacketNonce, PayloadClass},
};
use hub_crypto::PacketMetadata;
use hub_store::mailbox::{send_intent::CompactSend, test_support::Entropy};

#[test]
fn published_own_history_freezes_once_and_retries_identical_copy() {
    let f = Fixture::new();
    setup(&f);
    let publications = prepare(&f.store, &f.local.device, &card(&f, 1), 100).unwrap();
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
            delivery_id: DeliveryId::from_bytes([218; 16]),
            delivery_revision: 0,
            packet_seq: 218,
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
        PacketNonce::from_bytes([219; 24]),
        b"one own packet",
        &mut Entropy(218),
    )
    .unwrap();
    let draft = CompactSend::own_history(&packet, packet.delivery_id, 1, [220; 32]).unwrap();
    f.store.mailbox().insert_compact_send(&draft).unwrap();
    let pins = |_| Some(owner_service().public_key());
    assert!(
        crate::mailbox::send::materialize::own_history(
            &f.store,
            &f.local.device,
            draft.key(),
            pins,
            3000
        )
        .is_err()
    );
    for publication in &publications {
        super::packet_send::confirm(&f, publication);
    }
    crate::mailbox::send::materialize::own_history(
        &f.store,
        &f.local.device,
        draft.key(),
        pins,
        3001,
    )
    .unwrap();
    let frozen = f.store.mailbox().load_send(draft.key()).unwrap().unwrap();
    let inner: Inner = decode_canonical_body(frozen.inner.as_ref().unwrap()).unwrap();
    assert_eq!(inner.kind, InnerKind::OWN_HISTORY);
    assert_eq!(
        inner.artifact.as_slice(),
        hub_core::codec::encode_canonical_body(&packet).unwrap()
    );
    assert!(frozen.artifact.is_none());
    assert_eq!(frozen.row.not_after, Some(500_000));
    let service = Fixture::stores()[0];
    let first = hub_core::codec::encode_canonical_body(
        &f.store
            .mailbox()
            .sealed_send_copy(draft.key(), service)
            .unwrap(),
    )
    .unwrap();
    crate::mailbox::send::materialize::own_history(
        &f.store,
        &f.local.device,
        draft.key(),
        pins,
        4000,
    )
    .unwrap();
    let second = hub_core::codec::encode_canonical_body(
        &f.store
            .mailbox()
            .sealed_send_copy(draft.key(), service)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first, second);
    let header = frozen.row.destinations.as_slice()[0]
        .decode()
        .unwrap()
        .header
        .unwrap()
        .decode()
        .unwrap();
    assert!(header.grant_id.is_zero());
    assert_eq!(header.wake, Wake::NONE);
}
