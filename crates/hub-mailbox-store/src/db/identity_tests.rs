//! A service pin belongs to both durable images; endpoint rotation remains independent.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::test_support::Fixture;
use hub_crypto::mailbox::MailboxSigningKey;

#[test]
fn reopening_custody_under_a_different_service_key_is_refused_but_an_endpoint_may_rotate() {
    let f = Fixture::new(1);
    let message = f.store.message_path.clone();
    let ledger = f.store.ledger_path.clone();
    let config = f.store.config().clone();
    let clock = f.clock;
    drop(f.store);
    let mut changed = config.clone();
    changed.service_key = MailboxSigningKey::from_seed([123; 32].into()).public_key();
    assert!(matches!(
        Store::open(&message, &ledger, changed, clock, [124; 16]),
        Err(StoreError::Identity)
    ));
    let mut changed = config;
    changed.endpoint_key = MailboxSigningKey::from_seed([125; 32].into()).public_key();
    let reopened = Store::open(&message, &ledger, changed, clock, [126; 16]).unwrap();
    assert_eq!(reopened.incarnation().as_bytes(), &[9; 16]);
}
