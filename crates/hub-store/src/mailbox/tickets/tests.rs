//! Restored tickets use current issuer governance without fabricating missing certificates.
#![allow(clippy::unwrap_used)]
use super::MailboxError;
use crate::mailbox::test_support::{Fixture, owner_service};
use hub_core::mailbox::sync_types::ReceivedTicket;
#[test]
fn recovered_ticket_uses_latest_governance_and_remains_usable_without_root_device() {
    let f = Fixture::new();
    crate::mailbox::receipt_intent::tests::signed::install_ticket(&f);
    let prior = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())
        .unwrap()
        .unwrap();
    let received = ReceivedTicket {
        peer: f.peer.account(),
        ticket: prior.ticket().clone(),
        authority: prior.authority().clone(),
        ext: Default::default(),
    };
    let prepared = f
        .store
        .mailbox()
        .prepare_recovered_ticket(f.local.account(), &received, &f.peer.authority, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_ticket(prepared).unwrap();
    let current = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())
        .unwrap()
        .unwrap();
    assert!(current.certificate().is_none());
    assert_eq!(current.ticket().as_bytes(), received.ticket.as_bytes());
    assert_eq!(current.stores().unwrap().len(), 2);
    f.store
        .mailbox()
        .retire_ticket(f.local.account(), f.peer.account())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_recovered_ticket(f.local.account(), &received, &f.peer.authority, |_| Some(
                owner_service().public_key()
            ))
            .is_err()
    );
}
fn set_block(f: &Fixture, blocked: bool) {
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let mut projection = std::collections::BTreeMap::new();
    if blocked {
        projection.insert(
            f.peer.account(),
            hub_core::ids::OperationId::from_bytes([188; 32]),
        );
    }
    // Same trusted account-view projection writer used by the existing house block owner.
    crate::account_blocks::replace_in_write(&tx, f.local.account(), &projection).unwrap();
    tx.commit().unwrap();
}
#[test]
fn blocked_stranger_and_block_racing_existing_ticket_commit_preserve_the_house_decision() {
    let signer = Fixture::new();
    crate::mailbox::receipt_intent::tests::signed::install_ticket(&signer);
    let signed = signer
        .store
        .mailbox()
        .load_ticket(signer.local.account(), signer.peer.account())
        .unwrap()
        .unwrap();
    let received = ReceivedTicket {
        peer: signer.peer.account(),
        ticket: signed.ticket().clone(),
        authority: signed.authority().clone(),
        ext: Default::default(),
    };
    let f = Fixture::new();
    let prepare = || {
        f.store
            .mailbox()
            .prepare_recovered_ticket(f.local.account(), &received, &f.peer.authority, |_| {
                Some(owner_service().public_key())
            })
            .unwrap()
    };
    assert!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
    set_block(&f, true);
    assert!(matches!(
        f.store.mailbox().install_ticket(prepare()),
        Err(MailboxError::InvalidInput(_))
    ));
    assert!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .account_block(f.local.account(), f.peer.account())
            .unwrap()
            .is_some()
    );
    set_block(&f, false);
    f.store.mailbox().install_ticket(prepare()).unwrap();
    let before = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())
        .unwrap()
        .unwrap()
        .fingerprint();
    let ready = prepare();
    set_block(&f, true);
    assert!(matches!(
        f.store.mailbox().install_ticket(ready),
        Err(MailboxError::InvalidInput(_))
    ));
    assert_eq!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .unwrap()
            .fingerprint(),
        before
    );
    assert!(
        f.store
            .account_block(f.local.account(), f.peer.account())
            .unwrap()
            .is_some()
    );
    set_block(&f, false);
    f.store.mailbox().install_ticket(prepare()).unwrap();
    f.store
        .mailbox()
        .retire_ticket(f.local.account(), f.peer.account())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_recovered_ticket(f.local.account(), &received, &f.peer.authority, |_| Some(
                owner_service().public_key()
            ))
            .is_err()
    );
}
