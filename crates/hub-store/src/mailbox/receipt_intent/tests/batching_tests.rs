//! Receipt batch signing, soft placement and obligation transition are one atomic freeze.
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, evidence};
use hub_core::{
    codec::decode_canonical_body,
    mailbox::{
        copy::{Inner, InnerKind, Wake},
        receipt::DeviceReceipt,
    },
};

fn owed(f: &Fixture, id: u8, state: ReceiptState) -> ClientReceiptIntent {
    ClientReceiptIntent {
        account: f.local.account(),
        peer: f.peer.account(),
        logical_id: DeliveryId::from_bytes([id; 16]),
        revision: 1,
        receipt_state: state,
        device: f.local.device.device_id(),
        generation: 1,
        not_after: 0,
        source_not_after: 500_000,
        not_before_ms: 5000,
        state: ReceiptIntentState::OWED,
        batch_id: None,
        ext: Default::default(),
    }
}

#[test]
fn exact_receipt_batch_freezes_p_only_none_wake_and_latest_states_atomically() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let rows = vec![
        owed(&f, 40, ReceiptState::DELIVERED),
        owed(&f, 40, ReceiptState::READ),
        owed(&f, 41, ReceiptState::DELIVERED),
    ];
    for row in &rows {
        assert!(queue(&f.store, row));
    }
    let proof = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        b"template only",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_batch(&f.local.device, &rows, proof, 10_000, &mut Entropy(101))
        .unwrap();
    let key = prepared.key();
    let committed = f.store.mailbox().freeze_receipt_batch(prepared).unwrap();
    assert_eq!(committed.kind, InnerKind::RECEIPT);
    assert!(committed.hard_complete);
    assert_eq!(committed.soft_pending, 1);
    assert_eq!(committed.destinations.len(), 1);
    let destination = committed.destinations.as_slice()[0].decode().unwrap();
    assert_eq!(
        destination.ticket.decode().unwrap().store_id,
        Fixture::stores()[0]
    );
    assert_eq!(
        destination.header.unwrap().decode().unwrap().wake,
        Wake::NONE
    );
    let expected = 10_000 + 86_400_000 - hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(committed.not_after, Some(expected));
    let intent = f.store.mailbox().load_send(key).unwrap().unwrap();
    let inner: Inner = decode_canonical_body(intent.inner.as_ref().unwrap()).unwrap();
    let receipt: DeviceReceipt = decode_canonical_body(inner.artifact.as_slice()).unwrap();
    assert_eq!(receipt.entries.len(), 2);
    assert_eq!(
        receipt.entries.as_slice()[0].decode().unwrap().state,
        ReceiptState::READ
    );
    let queued = f
        .store
        .mailbox()
        .receipt_intent_page(f.local.account(), None, 64)
        .unwrap();
    assert_eq!(queued.entries.len(), 3);
    for row in queued.entries {
        assert_eq!(row.state, ReceiptIntentState::SENDING);
        assert_eq!(row.batch_id, Some(key.logical_id));
        assert_eq!(row.not_after, expected);
    }
    let first = encode_canonical_body(
        &f.store
            .mailbox()
            .sealed_send_copy(key, Fixture::stores()[0])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        first,
        encode_canonical_body(
            &f.store
                .mailbox()
                .sealed_send_copy(key, Fixture::stores()[0])
                .unwrap()
        )
        .unwrap()
    );
    f.store
        .mailbox()
        .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
        .unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .sealed_send_copy(key, Fixture::stores()[0]),
        Err(MailboxError::InvalidInput(_))
    ));
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        intent.inner
    );
    f.store
        .mailbox()
        .set_receipt_preference(f.local.account(), ReceiptPreference::Enabled)
        .unwrap();
    assert_eq!(
        first,
        encode_canonical_body(
            &f.store
                .mailbox()
                .sealed_send_copy(key, Fixture::stores()[0])
                .unwrap()
        )
        .unwrap()
    );
}

#[test]
fn disabling_after_batch_preparation_commits_neither_send_nor_sending_rows() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let row = owed(&f, 42, ReceiptState::DELIVERED);
    assert!(queue(&f.store, &row));
    let proof = evidence(
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        f.local.manifest(),
        b"template only",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_batch(&f.local.device, &[row], proof, 10_000, &mut Entropy(102))
        .unwrap();
    let key = prepared.key();
    f.store
        .mailbox()
        .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
        .unwrap();
    assert!(matches!(
        f.store.mailbox().freeze_receipt_batch(prepared),
        Err(MailboxError::StateChanged)
    ));
    assert!(f.store.mailbox().load_send(key).unwrap().is_none());
    assert_eq!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries[0]
            .state,
        ReceiptIntentState::OWED
    );
}
