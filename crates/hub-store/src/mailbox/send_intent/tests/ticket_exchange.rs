//! Complete signed ticket-control bytes survive restart and freeze once without receipt feedback.
//! Destination tickets here are shape fixtures; no remote grant admission or custody is fabricated.
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image};
use hub_core::{
    bounded::BoundedVec,
    mailbox::{copy::Wake, request::TicketExchange, ticket::ContactTicket},
    wire::Ed25519Signature,
};

fn exchange(f: &Fixture, marker: u8) -> TicketExchange {
    let mut locator = owner_image(f, 1, 1, 1).own_authority.decode().unwrap();
    locator.manifest_id = [0; 32];
    locator.revision = 0;
    locator.plaintext_hash = [0; 32];
    let mut capability = fixtures::ticket(1, false, 3600);
    capability.copy_key = [marker; 32];
    let ticket = f
        .local
        .device
        .sign_mailbox_ticket(
            f.local.account(),
            f.peer.account(),
            ContactTicket {
                stores: BoundedVec::new(vec![CanonicalBytes::from_value(&capability).unwrap()])
                    .unwrap(),
                issuer_device: f.local.device.device_id(),
                issuer_generation: f.local.device.generation(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    f.local
        .device
        .sign_mailbox_ticket_exchange(TicketExchange {
            logical_id: DeliveryId::from_bytes([91; 16]),
            sender: f.local.account(),
            recipient: f.peer.account(),
            certificate: CanonicalBytes::from_value(&f.local.certificate).unwrap(),
            ticket: CanonicalBytes::from_value(&ticket).unwrap(),
            authority: CanonicalBytes::from_value(&locator).unwrap(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap()
}

#[test]
fn signed_ticket_artifact_survives_restart_and_freezes_without_offline_authority() {
    let f = Fixture::new();
    let body = exchange(&f, 92);
    let exact = encode_canonical_body(&body).unwrap();
    let draft = CompactSend::ticket_exchange(&body, 1000, [93; 32]).unwrap();
    let key = draft.key();
    let row = f.store.mailbox().insert_compact_send(&draft).unwrap();
    assert_eq!(row.kind, InnerKind::TICKET_EXCHANGE);
    assert!(!row.receipts_allowed);
    assert!(row.not_after.is_none());
    let Fixture {
        store, directory, ..
    } = f;
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let loaded = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(loaded.artifact.as_deref(), Some(exact.as_slice()));
    assert!(loaded.inner.is_none());
    let destinations = [
        fixtures::ticket(1, false, 3600),
        fixtures::ticket(2, false, 7200),
    ];
    let prepared = store
        .mailbox()
        .prepare_send(key, loaded.row.generation, &destinations)
        .unwrap();
    let frozen = materialize_send(&prepared, &exact, None, 2000, Wake::NONE).unwrap();
    let row = store
        .mailbox()
        .freeze_send(key, prepared.generation, &frozen)
        .unwrap();
    let before = store
        .mailbox()
        .sealed_send_copy(key, destinations[0].store_id)
        .unwrap();
    let committed = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(committed.inner.as_deref(), Some(frozen.inner()));
    assert!(committed.artifact.is_none());
    let inner: hub_core::mailbox::copy::Inner = decode_canonical_body(frozen.inner()).unwrap();
    assert!(inner.authority.is_none());
    assert_eq!(inner.artifact.as_slice(), exact.as_slice());
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    assert_eq!(
        encode_canonical_body(&before).unwrap(),
        encode_canonical_body(
            &store
                .mailbox()
                .sealed_send_copy(key, destinations[0].store_id)
                .unwrap()
        )
        .unwrap()
    );
}

#[test]
fn another_signed_ticket_cannot_replace_the_retained_control_under_the_same_identity() {
    let f = Fixture::new();
    let first = exchange(&f, 94);
    let draft = CompactSend::ticket_exchange(&first, 1000, [95; 32]).unwrap();
    f.store.mailbox().insert_compact_send(&draft).unwrap();
    let changed = CompactSend::ticket_exchange(&exchange(&f, 96), 1000, [95; 32]).unwrap();
    assert!(matches!(
        f.store.mailbox().insert_compact_send(&changed),
        Err(MailboxError::ImmutableConflict)
    ));
    assert_eq!(
        f.store
            .mailbox()
            .load_send(draft.key())
            .unwrap()
            .unwrap()
            .artifact
            .unwrap(),
        encode_canonical_body(&first).unwrap()
    );
}

#[test]
fn cancelling_ticket_control_releases_staged_or_frozen_material_once() {
    for freeze in [false, true] {
        let f = Fixture::new();
        let body = exchange(&f, 97);
        let exact = encode_canonical_body(&body).unwrap();
        let draft = CompactSend::ticket_exchange(&body, 1000, [98; 32]).unwrap();
        let mut row = f.store.mailbox().insert_compact_send(&draft).unwrap();
        if freeze {
            row = f
                .store
                .mailbox()
                .prepare_send(
                    draft.key(),
                    row.generation,
                    &[fixtures::ticket(1, false, 3600)],
                )
                .unwrap();
            let frozen = materialize_send(&row, &exact, None, 2000, Wake::NONE).unwrap();
            f.store
                .mailbox()
                .freeze_send(draft.key(), row.generation, &frozen)
                .unwrap();
        }
        assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 1);
        let tx = crate::durable_write(&f.store.database()).unwrap();
        assert!(cancel_revision_in_write(&tx, draft.key(), 3000).unwrap());
        assert!(!cancel_revision_in_write(&tx, draft.key(), 3000).unwrap());
        tx.commit().unwrap();
        let usage = f.store.mailbox().send_pool_usage().unwrap();
        assert_eq!(usage.frozen_items, 0);
        assert_eq!(usage.frozen_bytes, 0);
        let ended = f.store.mailbox().load_send(draft.key()).unwrap().unwrap();
        assert_eq!(ended.row.phase, SendPhase::CANCELED);
        assert!(ended.inner.is_none() && ended.artifact.is_none());
    }
}
