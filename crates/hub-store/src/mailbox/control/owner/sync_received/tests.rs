//! Re-exporting received metadata cannot erase future bytes or revive retired permissions.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::{
    receipt_intent::tests::signed,
    test_support::{Fixture, owner_publication_image, owner_service},
};

fn current(f: &Fixture) -> ReceivedTicket {
    let ticket = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())
        .unwrap()
        .unwrap();
    ReceivedTicket {
        peer: f.peer.account(),
        ticket: ticket.ticket().clone(),
        authority: ticket.authority().clone(),
        ext: Default::default(),
    }
}

fn retain(f: &Fixture, value: &ReceivedTicket) -> Exact {
    let exact = CanonicalBytes::from_value(value).unwrap();
    let mut source = owner_publication_image(f, 1, 1, 1);
    source.received = BoundedVec::new(vec![exact.clone()]).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), source, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    exact
}

fn read_current(f: &Fixture) -> MailboxResult<Vec<Exact>> {
    read(&f.store.database().begin_read().unwrap(), f.local.account())
}

fn remove_current(f: &Fixture) {
    let tx = crate::durable_write(&f.store.database()).unwrap();
    persistence::remove(
        &tx,
        schema::MAILBOX_TICKETS,
        &[
            f.local.account().as_bytes().as_slice(),
            f.peer.account().as_bytes(),
        ]
        .concat(),
    )
    .unwrap();
    tx.commit().unwrap();
}

#[test]
fn current_ticket_reuses_matching_exact_received_envelope() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let mut value = current(&f);
    let region: Vec<u8> = [vec![2, 40], vec![99; 40]].concat();
    value.ext = postcard::from_bytes(&postcard::to_allocvec(&region).unwrap()).unwrap();
    let exact = retain(&f, &value);
    assert_eq!(read_current(&f).unwrap()[0].as_bytes(), exact.as_bytes());
}

#[test]
fn recovered_metadata_is_not_silently_dropped_or_made_a_current_ticket() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let exact = retain(&f, &current(&f));
    remove_current(&f);
    assert_eq!(read_current(&f).unwrap()[0].as_bytes(), exact.as_bytes());
    assert!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn recovered_ticket_lookup_is_peer_scoped_and_refuses_ambiguous_evidence() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let mut value = current(&f);
    retain(&f, &value);
    remove_current(&f);
    let repo = f.store.mailbox();
    assert!(
        repo.recovered_peer_ticket(f.local.account(), f.peer.account())
            .unwrap()
            == Some(value.clone())
    );
    assert!(
        repo.recovered_peer_ticket(f.local.account(), f.local.account())
            .unwrap()
            .is_none()
    );
    let region: Vec<u8> = [vec![2, 40], vec![99; 40]].concat();
    value.ext = postcard::from_bytes(&postcard::to_allocvec(&region).unwrap()).unwrap();
    retain(&f, &value);
    assert!(matches!(
        repo.recovered_peer_ticket(f.local.account(), f.peer.account()),
        Err(MailboxError::PendingAuthority)
    ));
    assert!(
        repo.load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn local_retirement_dominates_retained_recovered_capability() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    retain(&f, &current(&f));
    f.store
        .mailbox()
        .retire_ticket(f.local.account(), f.peer.account())
        .unwrap();
    assert!(read_current(&f).unwrap().is_empty());
}

#[test]
fn unresolved_recovered_alternatives_cannot_be_projected_as_one_ticket() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    retain(&f, &current(&f));
    signed::install_ticket_epoch(&f, 1, 2, [95; 16], [97; 32]);
    retain(&f, &current(&f));
    remove_current(&f);
    assert!(matches!(
        read_current(&f),
        Err(MailboxError::PendingAuthority)
    ));
}
