//! Production packet materialization reconciles installed epochs before choosing exact work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use crate::mailbox::send::{
    self, SendWork,
    attempt::{ContactObservation, PreparedContactAttempt},
};
use hub_core::codec::decode_canonical_body;
use hub_store::mailbox::test_support::{Fixture, tickets::install_ticket_epoch};
use send::attempt::tests::fixture::{facts, frozen};

#[test]
fn frozen_packet_installs_current_epoch_then_queries_old_copy_with_current_credentials() {
    let (f, key) = frozen();
    let service = Fixture::stores()[0];
    let original = f.store.mailbox().load_send(key).unwrap().unwrap();
    let inner: hub_core::mailbox::copy::Inner =
        decode_canonical_body(original.inner.as_ref().unwrap()).unwrap();
    let packet = decode_canonical_body(inner.artifact.as_slice()).unwrap();
    let old = PreparedContactAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Put(service),
        facts(3000),
        5000,
    )
    .unwrap();
    install_ticket_epoch(&f, 2, 2, [95; 16], [98; 32]);
    send::materialize::packet(
        &f.store,
        &f.local.device,
        &packet,
        |_| None,
        5000,
        hub_core::mailbox::copy::Wake::MESSAGE,
    )
    .unwrap();
    let changed = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(changed.inner, original.inner);
    assert_eq!(changed.row.not_after, original.row.not_after);
    assert_eq!(changed.row.intent_seed, original.row.intent_seed);
    let status = SendWork::StatusVariant {
        store: service,
        copy_id: old.copy_id(),
    };
    let work = send::next_work(&changed.row, facts(5000)).unwrap();
    assert!(work.contains(&status));
    assert!(!work.contains(&SendWork::Put(service)));
    let attempt =
        PreparedContactAttempt::prepare(&f.store, &f.local.device, key, status, facts(5000), 7000)
            .unwrap();
    assert_eq!(attempt.copy_id(), old.copy_id());
    assert_eq!(attempt.ticket().epoch, 2);
    assert_eq!(attempt.ticket().copy_key, [98; 32]);
    let settled = attempt
        .observe(&f.store, ContactObservation::Gone, 5000)
        .unwrap();
    assert!(
        send::next_work(&settled, facts(5000))
            .unwrap()
            .contains(&SendWork::Put(service))
    );
    let before_generation = settled.generation;
    send::materialize::packet(
        &f.store,
        &f.local.device,
        &packet,
        |_| None,
        5001,
        hub_core::mailbox::copy::Wake::MESSAGE,
    )
    .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .generation,
        before_generation
    );
}
