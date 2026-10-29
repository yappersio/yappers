//! Same-grant revisions and fresh-MRS grant namespaces follow distinct signed floors.

use super::*;

#[test]
fn new_grant_namespace_can_restart_revision_only_at_a_higher_signed_epoch() {
    let f = Fixture::new();
    let (key, inner) = frozen(&f);
    signed::install_ticket_epoch(&f, 2, 1, [96; 16], [98; 32]);
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    let old = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let prepared = f
        .store
        .mailbox()
        .prepare_contact_epoch_variant(
            key,
            old.generation,
            &ticket,
            Fixture::stores()[0],
            172_800_001,
        )
        .unwrap()
        .unwrap();
    let next = f.store.mailbox().install_epoch_variant(prepared).unwrap();
    let destination = next.destinations.as_slice()[0].decode().unwrap();
    assert_eq!(destination.ticket.decode().unwrap().grant_revision, 1);
    assert_ne!(
        destination
            .header
            .as_ref()
            .unwrap()
            .decode()
            .unwrap()
            .grant_id,
        destination.prior.as_slice()[0]
            .decode()
            .unwrap()
            .header
            .decode()
            .unwrap()
            .grant_id
    );
    assert_eq!(next.inner_hash, old.inner_hash);
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        Some(inner)
    );
    assert!(matches!(
        f.store.mailbox().prepare_contact_epoch_variant(
            key,
            next.generation,
            &ticket,
            Fixture::stores()[0],
            172_800_002
        ),
        Err(MailboxError::Stale)
    ));
}

#[test]
fn ordinary_transition_cannot_replace_header_or_drop_old_commit_evidence() {
    let f = Fixture::new();
    let (key, _) = frozen(&f);
    let prepared = changed(&f, key, 2, false);
    let row = f.store.mailbox().install_epoch_variant(prepared).unwrap();
    let mut next = row.clone();
    let mut destinations = row.destinations.as_slice().to_vec();
    let mut destination = destinations[0].decode().unwrap();
    let mut header = destination.header.unwrap().decode().unwrap();
    header.not_after += 1;
    destination.header = Some(CanonicalBytes::from_value(&header).unwrap());
    destinations[0] = CanonicalBytes::from_value(&destination).unwrap();
    next.destinations = BoundedVec::new(destinations).unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .transition_send(key, row.generation, &next),
        Err(MailboxError::ImmutableConflict)
    ));
    let original = row.destinations.as_slice()[0]
        .decode()
        .unwrap()
        .prior
        .as_slice()[0]
        .decode()
        .unwrap()
        .header
        .decode()
        .unwrap()
        .copy_id;
    let committed = f
        .store
        .mailbox()
        .apply_variant_evidence(
            key,
            Fixture::stores()[0],
            original,
            VariantEvidence::Committed {
                observed_at_ms: 172_800_002,
            },
        )
        .unwrap();
    let gone = f
        .store
        .mailbox()
        .apply_variant_evidence(
            key,
            Fixture::stores()[0],
            original,
            VariantEvidence::Gone {
                observed_at_ms: 172_800_003,
            },
        )
        .unwrap();
    assert_eq!(gone.progress, DeliveryProgress::SENT);
    assert!(
        gone.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .prior
            .as_slice()[0]
            .decode()
            .unwrap()
            .ever_committed
    );
    assert!(!committed.hard_complete);
}
