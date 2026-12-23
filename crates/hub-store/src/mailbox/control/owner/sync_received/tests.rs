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

/// Decision 2026-11-22: a large circle's received tickets all sync. Past the old 4,096 rows the
/// read keeps every current ticket, and only past one per relationship peer is it refused.
#[test]
fn received_tickets_of_a_full_friend_list_all_sync() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let local = f.local.account();
    let key = [local.as_bytes().as_slice(), f.peer.account().as_bytes()].concat();
    let template = {
        let read = f.store.database().begin_read().unwrap();
        let table = read.open_table(schema::MAILBOX_TICKETS).unwrap();
        let bytes = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
        decode_canonical_body::<ClientTicketRow>(&bytes).unwrap()
    };
    let fill = |count: usize| {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        for index in 0..count {
            let mut peer = [0x5a_u8; 32];
            peer[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
            let mut row = template.clone();
            row.peer = AccountId::from_bytes(peer);
            persistence::put(
                &tx,
                schema::MAILBOX_TICKETS,
                &[local.as_bytes().as_slice(), &peer].concat(),
                &hub_core::codec::encode_canonical_body(&row).unwrap(),
            )
            .unwrap();
        }
        tx.commit().unwrap();
    };
    // The installed ticket plus 4,200 more: past the old bound.
    fill(4_200);
    assert_eq!(read_current(&f).unwrap().len(), 4_201);
    // One per relationship peer at most.
    fill(MAX_RECEIVED_TICKETS);
    assert!(read_current(&f).is_err());
}

/// R7 (never-brick 2026-11-29): rows of former friends stay REVOKED so nothing can revive them,
/// but they are history. Past twice the live bound of revoked rows the read still succeeds and
/// carries only the live tickets.
#[test]
fn revoked_ticket_history_past_twice_the_bound_never_fails_the_read() {
    let f = Fixture::new();
    signed::install_ticket(&f);
    let local = f.local.account();
    let key = [local.as_bytes().as_slice(), f.peer.account().as_bytes()].concat();
    let mut template = {
        let read = f.store.database().begin_read().unwrap();
        let table = read.open_table(schema::MAILBOX_TICKETS).unwrap();
        let bytes = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
        decode_canonical_body::<ClientTicketRow>(&bytes).unwrap()
    };
    template.state = ClientTicketStatus::REVOKED;
    let tx = crate::durable_write(&f.store.database()).unwrap();
    for index in 0..2 * MAX_RECEIVED_TICKETS + 1 {
        let mut peer = [0x6b_u8; 32];
        peer[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
        let mut row = template.clone();
        row.peer = AccountId::from_bytes(peer);
        persistence::put(
            &tx,
            schema::MAILBOX_TICKETS,
            &[local.as_bytes().as_slice(), &peer].concat(),
            &hub_core::codec::encode_canonical_body(&row).unwrap(),
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let values = read_current(&f).unwrap();
    assert_eq!(values.len(), 1);
}
