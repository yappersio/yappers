//! Current signed owner state supplies exact initial own destinations; wrong actors have no effects.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::{
    send_intent::tests::fixtures,
    test_support::{Fixture, owner_image, owner_service},
};

#[test]
fn own_preparation_derives_current_keys_and_keeps_staged_packet_exact() {
    let f = Fixture::new();
    let account = f.local.account();
    let image = owner_image(&f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, image, |_| Some(owner_service().public_key()))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let mut packet = fixtures::packet(true);
    packet.from_account = account;
    packet.to_account = account;
    packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
    let draft =
        CompactSend::own_history(&packet, DeliveryId::from_bytes([211; 16]), 1, [212; 32]).unwrap();
    let row = f.store.mailbox().insert_compact_send(&draft).unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_own_send(&f.sibling, draft.key(), row.generation)
            .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    let next = f
        .store
        .mailbox()
        .prepare_own_send(&f.local.device, draft.key(), row.generation)
        .unwrap();
    assert_eq!(next.destinations.len(), 2);
    let secret = MailboxSecret::from_bytes([37; 32].into());
    for exact in next.destinations.as_slice() {
        let ticket = exact.decode().unwrap().ticket.decode().unwrap();
        assert!(ticket.grant_id.is_zero());
        assert_eq!(ticket.epoch, 1);
        assert_eq!(
            ticket.outer_key,
            secret
                .outer_key(ticket.store_id, 1)
                .unwrap()
                .public_key()
                .into_bytes()
        );
        assert_eq!(
            ticket.copy_key,
            *secret.own_copy_key(ticket.store_id).unwrap()
        );
    }
    let retained = f.store.mailbox().load_send(draft.key()).unwrap().unwrap();
    assert_eq!(
        retained.artifact.unwrap(),
        encode_canonical_body(&packet).unwrap()
    );
    assert_eq!(retained.row.intent_seed, [212; 32]);
    assert!(retained.row.inner_hash.is_none());
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_own_send(&f.local.device, draft.key(), row.generation)
            .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}
