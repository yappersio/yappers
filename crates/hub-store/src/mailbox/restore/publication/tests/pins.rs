//! Pins are acquired and released by the production frozen-send transactions.
use super::resolution::candidate;
use super::*;
use crate::mailbox::send_intent::tests::fixtures;
use crate::mailbox::send_intent::{self, CompactSend, PacketSendOptions, SendKey};
use hub_core::{bounded::BoundedVec, mailbox::storage_types::client_send::SendPhase};

fn freeze(f: &Fixture, owner: &PublicationAuthority, marker: u8) -> (SendKey, Vec<u8>) {
    let mut packet = fixtures::packet(false);
    packet.from_account = f.local.account();
    packet.from_device = f.local.device.device_id();
    packet.delivery_id = hub_core::ids::DeliveryId::from_bytes([marker; 16]);
    packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let draft = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [marker; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let first = f.store.mailbox().insert_compact_send(&draft).unwrap();
    let mut ticket = fixtures::ticket(1, false, 86_400);
    ticket.store_id = owner.store();
    let row = f
        .store
        .mailbox()
        .prepare_send(draft.key(), first.generation, &[ticket])
        .unwrap();
    let mut authority = fixtures::authority(&artifact).decode().unwrap();
    let mut certificate = authority.certificate.decode().unwrap();
    certificate.device_id = f.local.device.device_id();
    certificate.device_generation = f.local.device.generation();
    authority.certificate = CanonicalBytes::from_value(&certificate).unwrap();
    let mut locator = authority.account.decode().unwrap();
    let mut route = locator.routes.as_slice()[0].decode().unwrap();
    let mut intro = route.store.decode().unwrap();
    intro.store_id = owner.store();
    route.store = CanonicalBytes::from_value(&intro).unwrap();
    route.record_id = [marker; 32];
    locator.routes = BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap();
    authority.account = CanonicalBytes::from_value(&locator).unwrap();
    let frozen = send_intent::materialize_send(
        &row,
        &artifact,
        Some(CanonicalBytes::from_value(&authority).unwrap()),
        172_800_000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    f.store
        .mailbox()
        .freeze_send(draft.key(), row.generation, &frozen)
        .unwrap();
    (draft.key(), frozen.inner().to_vec())
}
fn cancel(f: &Fixture, key: SendKey) {
    let row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let mut canceled = row.clone();
    canceled.phase = SendPhase::CANCELED;
    canceled.soft_pending = 0;
    f.store
        .mailbox()
        .transition_send(key, row.generation, &canceled)
        .unwrap();
}
#[test]
fn pinned_confirmations_use_local_age_and_keep_exact_inners_through_counter_rollback() {
    let (f, owner) = setup();
    let pages = vec![vec![7; 100]];
    let revision = u64::from(f.local.manifest().id_body.generation);
    let mut previous = None;
    let mut frozen = Vec::new();
    for marker in 120..130 {
        let mut input = candidate(&owner, &pages, marker);
        let mut head = input.head.decode().unwrap();
        head.revision = if marker < 125 {
            1_000_000 + u64::from(marker)
        } else {
            u64::from(marker) - 124
        };
        input.head = CanonicalBytes::from_value(&head).unwrap();
        let published = f
            .store
            .mailbox()
            .persist_authority_candidate(
                input,
                &f.local.authority,
                revision,
                true,
                previous.as_ref(),
                [77; 32],
            )
            .unwrap();
        frozen.push(freeze(&f, &owner, marker));
        previous = Some(published);
    }
    for marker in 120..130 {
        assert_eq!(
            f.store
                .mailbox()
                .durable_publication(f.local.account(), [marker; 16])
                .unwrap()
                .is_some(),
            marker >= 122
        );
    }
    for (key, exact) in frozen {
        assert_eq!(
            f.store
                .mailbox()
                .load_send(key)
                .unwrap()
                .unwrap()
                .inner
                .as_deref(),
            Some(exact.as_slice())
        );
        cancel(&f, key);
    }
    assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}
#[test]
fn a_record_adopted_after_freezing_does_not_underflow_when_the_send_is_released() {
    let (f, owner) = setup();
    let (key, _) = freeze(&f, &owner, 131);
    let pages = vec![vec![7; 100]];
    f.store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 131),
            &f.local.authority,
            u64::from(f.local.manifest().id_body.generation),
            true,
            None,
            [77; 32],
        )
        .unwrap();
    cancel(&f, key);
    assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}
