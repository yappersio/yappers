//! Advisory targets have one bounded durable source and never need a root session.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};

fn install(f: &Fixture) {
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
}

#[test]
fn only_current_sorted_rosters_supply_targets_and_grant_rows_are_not_loaded() {
    let f = Fixture::new();
    assert!(
        f.store
            .mailbox()
            .pairing_slot_targets(f.local.account(), |_| None)
            .unwrap()
            .is_empty()
    );
    install(&f);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(schema::MAILBOX_OWN_GRANTS)
        .unwrap()
        .insert(b"unrelated unreadable ledger".as_slice(), &[255][..])
        .unwrap();
    tx.commit().unwrap();
    let actual = f
        .store
        .mailbox()
        .pairing_slot_targets(f.local.account(), |_| Some(owner_service().public_key()))
        .unwrap();
    let actual = actual
        .iter()
        .map(|target| {
            let target = target.decode().unwrap();
            (target.store_id, target.allocation)
        })
        .collect::<Vec<_>>();
    let expected = Fixture::stores()
        .into_iter()
        .map(|store| {
            (
                store,
                f.local
                    .mnemonic
                    .derive_mailbox_root(store)
                    .unwrap()
                    .allocation(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    assert!(
        f.store
            .mailbox()
            .pairing_slot_targets(f.peer.account(), |_| None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn missing_pin_or_unsupported_owner_never_produces_targets() {
    let f = Fixture::new();
    install(&f);
    assert!(matches!(
        f.store
            .mailbox()
            .pairing_slot_targets(f.local.account(), |_| None),
        Err(MailboxError::PendingAuthority)
    ));
    let key = owner_key(f.local.account());
    let mut bytes = {
        let read = f.store.database().begin_read().unwrap();
        read.open_table(schema::MAILBOX_CONTROL)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec()
    };
    bytes.extend_from_slice(&[3, 3, 1, 42]);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(schema::MAILBOX_CONTROL)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .pairing_slot_targets(f.local.account(), |_| Some(owner_service().public_key())),
        Err(MailboxError::Canonical(
            hub_core::codec::CanonicalWireError::Unknown(_)
        ))
    ));
}
