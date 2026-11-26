//! A higher-format decoder applies accepted content once without repeating transport signals.

use super::*;
use crate::mailbox::{
    MailboxError,
    own_history::Effect,
    parked::{ParkedMailbox, prepare_parked_mailbox},
};
use hub_core::codec::{decode_canonical_body, encode_canonical_body};
use hub_core::packet::PacketEnvelope;

fn park_as_earlier_decoder(fixture: &Fixture, body: &OwnBody) {
    let earlier_format = hub_core::FORMAT_LEVEL.checked_sub(1).unwrap();
    let account = fixture.local.account();
    let mut prepared = fixture
        .store
        .mailbox()
        .prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[],
            &mut Entropy(161),
        )
        .unwrap();
    let packet: PacketEnvelope = decode_canonical_body(&body.packet_bytes).unwrap();
    let mut parked = prepare_parked_mailbox(&body.input(account), packet.packet_id).unwrap();
    parked.format_level = earlier_format;
    prepared.effect = Effect::Park(parked);
    fixture
        .store
        .mailbox()
        .commit_own_history(prepared)
        .unwrap();
    assert_eq!(one(fixture).format_level(), earlier_format);
    for store in Fixture::stores() {
        let acks = fixture
            .store
            .mailbox()
            .pending_acks(account, store, 64)
            .unwrap();
        fixture
            .store
            .mailbox()
            .acknowledge_entries(account, store, &acks)
            .unwrap();
    }
}

fn one(fixture: &Fixture) -> ParkedMailbox {
    fixture
        .store
        .mailbox()
        .parked_mailbox_page(fixture.local.account(), hub_core::FORMAT_LEVEL, None, 64)
        .unwrap()
        .rows
        .remove(0)
}

#[test]
fn higher_format_replay_keeps_portable_proof_and_atomically_applies_known_history_once() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Local);
    park_as_earlier_decoder(&fixture, &body);
    // Transport-only cleanup must not erase the original custody authorization
    // needed to interpret accepted future content after its mailbox deadline.
    let mut cursor = Some(Default::default());
    while let Some(next) = cursor {
        cursor = fixture
            .store
            .mailbox()
            .cleanup_receive(account, 10_000_000, next)
            .unwrap()
            .next;
    }
    let parked = one(&fixture);
    assert_eq!(
        parked.inner().unwrap().exact_bytes(),
        body.inner.exact_bytes()
    );
    assert_eq!(
        encode_canonical_body(&parked.header().unwrap()).unwrap(),
        encode_canonical_body(&body.header).unwrap()
    );
    assert!(
        fixture
            .store
            .message_archive()
            .message(account, crate::dm_id_fixtures::bound_id(account, 61))
            .unwrap()
            .is_none()
    );
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history_replay(&parked, &fixture.local.device, &[], &mut Entropy(162))
        .unwrap();
    let result = fixture
        .store
        .mailbox()
        .commit_own_history(prepared)
        .unwrap();
    assert!(result.changed);
    assert!(!result.parked);
    assert!(
        fixture
            .store
            .message_archive()
            .message(account, crate::dm_id_fixtures::bound_id(account, 61))
            .unwrap()
            .is_some()
    );
    assert!(
        fixture
            .store
            .mailbox()
            .parked_mailbox_page(account, hub_core::FORMAT_LEVEL + 1, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    for store in Fixture::stores() {
        assert!(
            fixture
                .store
                .mailbox()
                .pending_acks(account, store, 64)
                .unwrap()
                .is_empty()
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
    let repeat = fixture
        .store
        .mailbox()
        .prepare_own_history_replay(&parked, &fixture.local.device, &[], &mut Entropy(163))
        .unwrap();
    assert!(matches!(
        fixture.store.mailbox().commit_own_history(repeat),
        Err(MailboxError::StateChanged)
    ));
}

#[test]
fn an_exact_parked_row_change_prevents_semantic_commit_and_preserves_its_bytes() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Local);
    park_as_earlier_decoder(&fixture, &body);
    let parked = one(&fixture);
    let original = parked.exact_bytes().to_vec();
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history_replay(&parked, &fixture.local.device, &[], &mut Entropy(164))
        .unwrap();
    fixture
        .store
        .mailbox()
        .retain_parked_mailbox(&parked)
        .unwrap();
    assert!(matches!(
        fixture.store.mailbox().commit_own_history(prepared),
        Err(MailboxError::StateChanged)
    ));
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
    assert_eq!(rows.rows[0].exact_bytes(), original);
}

#[test]
fn still_unknown_replay_updates_only_its_format_level_and_never_acks_again() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let mut entry = message(&fixture);
    entry.kind = postcard::from_bytes(&[99]).unwrap();
    entry.payload = hub_core::bounded::BoundedBytes::new(vec![7, 8, 9]).unwrap();
    let body = OwnBody::new(&fixture, entry, Targets::Local);
    park_as_earlier_decoder(&fixture, &body);
    let parked = one(&fixture);
    let original = parked.exact_bytes().to_vec();
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history_replay(&parked, &fixture.local.device, &[], &mut Entropy(165))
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
            .mailbox()
            .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    let rows = fixture
        .store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL + 1, None, 64)
        .unwrap();
    assert_eq!(rows.rows[0].exact_bytes(), original);
    for store in Fixture::stores() {
        assert!(
            fixture
                .store
                .mailbox()
                .pending_acks(account, store, 64)
                .unwrap()
                .is_empty()
        );
    }
}
