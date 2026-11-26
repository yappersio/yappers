//! Real portable proofs and atomic own-history effects without a live connection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod effects;
mod fixture;
mod keys;
mod replay;
use super::super::{
    inbox_state::ReceiveContent,
    test_support::{Entropy, Fixture},
};
use fixture::*;
use hub_core::{
    codec::encode_canonical_body,
    ids::{DeliveryId, PacketId},
    mailbox::{inbox::AckDisposition, storage_types::client_receive::ClientReceiveUsage},
};
use redb::ReadableDatabase;

#[test]
fn own_history_commits_once_acks_both_stores_and_never_owes_a_receipt() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Local);
    for expected_changed in [true, false] {
        let prepared = fixture
            .store
            .mailbox()
            .prepare_own_history(
                body.input(account),
                &fixture.local.device,
                &[],
                &mut Entropy(150),
            )
            .unwrap();
        let result = fixture
            .store
            .mailbox()
            .commit_own_history(prepared)
            .unwrap();
        assert_eq!(result.changed, expected_changed);
        assert!(!result.catchup_pending);
    }
    let message = fixture
        .store
        .message_archive()
        .message(account, crate::dm_id_fixtures::bound_id(account, 61))
        .unwrap()
        .unwrap();
    assert_eq!(message.packet_id(), PacketId::from_bytes([62; 32]));
    for store in Fixture::stores() {
        let acks = fixture
            .store
            .mailbox()
            .pending_acks(account, store, 64)
            .unwrap();
        assert_eq!(acks.len(), 1);
        assert_eq!(
            acks[0].decode().unwrap().disposition,
            AckDisposition::STORED
        );
    }
    assert!(
        fixture
            .store
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(fixture.directory.path().exists());
}

#[test]
fn an_ack_capacity_failure_rolls_back_the_prepared_history_effect() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Local);
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[],
            &mut Entropy(151),
        )
        .unwrap();
    let held = prepared.held.clone();
    // One remaining row permits held custody, then the first ACK exhausts the
    // actual configured quota after the history effect has been staged.
    let occupied = super::super::inbox_state::storage::RECEIVE.rows - 1;
    let db = fixture.store.database();
    let tx = crate::durable_write(&db).unwrap();
    tx.open_table(super::super::schema::MAILBOX_RECEIVE_USAGE)
        .unwrap()
        .insert(
            b"global".as_slice(),
            encode_canonical_body(&ClientReceiveUsage {
                rows: occupied,
                bytes: 0,
                ext: Default::default(),
            })
            .unwrap()
            .as_slice(),
        )
        .unwrap();
    tx.commit().unwrap();
    let outcome = fixture.store.mailbox().commit_own_history(prepared);
    assert!(
        matches!(outcome, Err(super::super::MailboxError::Capacity(_))),
        "unexpected atomic ACK outcome: {outcome:?}"
    );
    assert!(
        fixture
            .store
            .message_archive()
            .message(account, crate::dm_id_fixtures::bound_id(account, 61))
            .unwrap()
            .is_none()
    );
    let identity = super::super::inbox_state::identity(
        held.account,
        held.peer,
        held.logical_id,
        held.revision,
        held.kind,
    );
    let read = db.begin_read().unwrap();
    assert!(
        read.open_table(super::super::schema::MAILBOX_RECEIVE_IDENTITIES)
            .unwrap()
            .get(super::super::inbox_state::held_key(account, &identity).as_slice())
            .unwrap()
            .is_none()
    );
    let usage = read
        .open_table(super::super::schema::MAILBOX_RECEIVE_USAGE)
        .unwrap();
    let usage: ClientReceiveUsage = hub_core::codec::decode_canonical_body(
        usage.get(b"global".as_slice()).unwrap().unwrap().value(),
    )
    .unwrap();
    assert_eq!(usage.rows, occupied);
    assert_eq!(usage.bytes, 0);
    assert!(
        fixture
            .store
            .mailbox()
            .pending_acks(account, Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn decrypted_future_history_is_parked_exactly_and_acknowledged_without_interpretation() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let mut entry = message(&fixture);
    entry.kind = postcard::from_bytes(&[99]).unwrap();
    entry.payload = hub_core::bounded::BoundedBytes::new(vec![7, 8, 9]).unwrap();
    let body = OwnBody::new(&fixture, entry, Targets::Local);
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[],
            &mut Entropy(152),
        )
        .unwrap();
    let result = fixture
        .store
        .mailbox()
        .commit_own_history(prepared)
        .unwrap();
    assert!(result.parked);
    assert!(!result.changed);
    assert!(
        fixture
            .store
            .message_archive()
            .message(account, crate::dm_id_fixtures::bound_id(account, 61))
            .unwrap()
            .is_none()
    );
    let rows = fixture
        .store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL + 1, None, 64)
        .unwrap();
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(
        rows.rows[0].inner().unwrap().exact_bytes(),
        body.inner.exact_bytes()
    );
    assert_eq!(
        fixture
            .store
            .mailbox()
            .pending_acks(account, Fixture::stores()[0], 64)
            .unwrap()[0]
            .decode()
            .unwrap()
            .disposition,
        AckDisposition::STORED
    );
}
