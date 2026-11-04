//! Verified installed ticket CAS authorizes only bounded outer variants, never new Inner bytes.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::tests::fixtures;
mod namespaces;
mod own;
use super::*;
use crate::mailbox::{receipt_intent::tests::signed, test_support::Fixture};

pub(in crate::mailbox::send_intent) fn frozen(f: &Fixture) -> (SendKey, Vec<u8>) {
    signed::install_ticket(f);
    let ticket = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())
        .unwrap()
        .unwrap();
    // Local artifact-shape fixture: the epoch proof being tested is the real
    // root/current-device signed ticket, not a claim about this packet's signature.
    let mut packet = fixtures::packet(false);
    packet.from_account = f.local.account();
    packet.to_account = f.peer.account();
    packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
    let compact = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [44; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let row = f.store.mailbox().insert_compact_send(&compact).unwrap();
    let row = f
        .store
        .mailbox()
        .prepare_send(compact.key(), row.generation, &ticket.stores().unwrap())
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(fixtures::authority(&artifact)),
        172_800_000,
        hub_core::mailbox::copy::Wake::MESSAGE,
    )
    .unwrap();
    f.store
        .mailbox()
        .freeze_send(compact.key(), row.generation, &frozen)
        .unwrap();
    (compact.key(), frozen.inner().to_vec())
}

fn changed(f: &Fixture, key: SendKey, epoch: u32, fresh_mrs: bool) -> PreparedEpochVariant {
    signed::install_ticket_epoch(
        f,
        epoch,
        epoch,
        [95; 16],
        [if fresh_mrs { 98 } else { 97 }; 32],
    );
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    let row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    f.store
        .mailbox()
        .prepare_contact_epoch_variant(
            key,
            row.generation,
            &ticket,
            Fixture::stores()[0],
            172_800_001,
        )
        .unwrap()
        .unwrap()
}

#[test]
fn explicit_variant_keeps_inner_seed_deadline_and_exact_prior_header_across_restart() {
    let f = Fixture::new();
    let (key, inner) = frozen(&f);
    let before = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let old = before.destinations.as_slice()[0].decode().unwrap();
    let prepared = changed(&f, key, 2, false);
    let installed = f.store.mailbox().install_epoch_variant(prepared).unwrap();
    let new = installed.destinations.as_slice()[0].decode().unwrap();
    assert_eq!(installed.intent_seed, before.intent_seed);
    assert_eq!(installed.not_after, before.not_after);
    assert_eq!(installed.inner_hash, before.inner_hash);
    assert!(new.prior.as_slice()[0].decode().unwrap().ticket == old.ticket);
    assert!(new.prior.as_slice()[0].decode().unwrap().header == old.header.unwrap());
    let old_header = new.prior.as_slice()[0]
        .decode()
        .unwrap()
        .header
        .decode()
        .unwrap();
    let new_header = new.header.as_ref().unwrap().decode().unwrap();
    assert_eq!(new_header.copy_id, old_header.copy_id);
    assert_eq!(new_header.wake, old_header.wake);
    assert_eq!(new_header.size_class, old_header.size_class);
    assert!(new_header.ext == old_header.ext);
    let first = encode_canonical_body(
        &f.store
            .mailbox()
            .sealed_send_copy(key, Fixture::stores()[0])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        Some(inner)
    );
    let path = f.directory.path().to_path_buf();
    drop(f.store);
    let reopened = crate::Store::open(Some(&path)).unwrap();
    assert_eq!(
        first,
        encode_canonical_body(
            &reopened
                .mailbox()
                .sealed_send_copy(key, Fixture::stores()[0])
                .unwrap()
        )
        .unwrap()
    );
}

#[test]
fn authority_or_row_cas_change_refuses_a_prepared_variant_without_mutating_bytes() {
    let f = Fixture::new();
    let (key, inner) = frozen(&f);
    let prepared = changed(&f, key, 2, true);
    signed::install_ticket_epoch(&f, 3, 3, [95; 16], [99; 32]);
    assert!(matches!(
        f.store.mailbox().install_epoch_variant(prepared),
        Err(MailboxError::StateChanged)
    ));
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    let row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let prepared = f
        .store
        .mailbox()
        .prepare_contact_epoch_variant(
            key,
            row.generation,
            &ticket,
            Fixture::stores()[0],
            172_800_001,
        )
        .unwrap()
        .unwrap();
    f.store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: Fixture::stores()[0],
                retry_at_ms: 172_800_002,
            },
        )
        .unwrap();
    assert!(matches!(
        f.store.mailbox().install_epoch_variant(prepared),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        Some(inner)
    );
}

#[test]
fn old_uncertain_id_is_retained_and_its_later_commit_wins_without_counting_new_ticket() {
    let f = Fixture::new();
    let (key, _) = frozen(&f);
    f.store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: Fixture::stores()[0],
                retry_at_ms: 172_800_001,
            },
        )
        .unwrap();
    let prepared = changed(&f, key, 2, true);
    let installed = f.store.mailbox().install_epoch_variant(prepared).unwrap();
    assert_eq!(installed.progress, DeliveryProgress::SENDING);
    let destination = installed.destinations.as_slice()[0].decode().unwrap();
    let previous = destination.prior.as_slice()[0].decode().unwrap();
    assert!(previous.uncertain);
    let old_id = previous.header.decode().unwrap().copy_id;
    assert_ne!(
        old_id,
        destination.header.unwrap().decode().unwrap().copy_id
    );
    assert!(matches!(
        f.store
            .mailbox()
            .sealed_send_copy(key, Fixture::stores()[0]),
        Err(MailboxError::InvalidInput(_))
    ));
    let committed = f
        .store
        .mailbox()
        .apply_copy_evidence(
            key,
            old_id,
            SendEvidence::StoreCommitted {
                store: Fixture::stores()[0],
                observed_at_ms: 172_800_002,
            },
        )
        .unwrap();
    assert_eq!(committed.progress, DeliveryProgress::SENT);
    assert!(
        committed.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .has_custody()
            .unwrap()
    );
    assert!(matches!(
        f.store
            .mailbox()
            .sealed_send_copy(key, Fixture::stores()[0]),
        Err(MailboxError::InvalidInput(_))
    ));
    signed::install_ticket_epoch(&f, 3, 3, [95; 16], [99; 32]);
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_contact_epoch_variant(
                key,
                committed.generation,
                &ticket,
                Fixture::stores()[0],
                172_800_003
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn fourth_prior_variant_is_retained_and_fifth_is_capacity_without_ordinary_mutation() {
    let f = Fixture::new();
    let (key, _) = frozen(&f);
    for epoch in 2..=5 {
        let prepared = changed(&f, key, epoch, false);
        f.store.mailbox().install_epoch_variant(prepared).unwrap();
    }
    let before = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    assert_eq!(
        before.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .prior
            .len(),
        4
    );
    signed::install_ticket_epoch(&f, 6, 6, [95; 16], [97; 32]);
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    assert!(matches!(
        f.store.mailbox().prepare_contact_epoch_variant(
            key,
            before.generation,
            &ticket,
            Fixture::stores()[0],
            172_800_001
        ),
        Err(MailboxError::Capacity(MailboxPool::Metadata))
    ));
    let mut forged = before.clone();
    let mut destinations = forged.destinations.as_slice().to_vec();
    let mut destination = destinations[0].decode().unwrap();
    destination.prior = BoundedVec::new(Vec::new()).unwrap();
    destinations[0] = CanonicalBytes::from_value(&destination).unwrap();
    forged.destinations = BoundedVec::new(destinations).unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .transition_send(key, before.generation, &forged),
        Err(MailboxError::ImmutableConflict)
    ));
    assert_eq!(
        encode_canonical_body(&f.store.mailbox().load_send(key).unwrap().unwrap().row).unwrap(),
        encode_canonical_body(&before).unwrap()
    );
}
