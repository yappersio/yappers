//! Public-ID knowledge never registers another allocation's control namespace.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedBytes,
    mailbox_next::{
        allocation_binding::{AllocationBindingExtensions, grant_id},
        ids::AllocationId,
    },
};

#[test]
fn foreign_binding_is_per_entry_conflict_and_independent_entry_commits() {
    let f = Fixture::new(1);
    let foreign = AllocationId::from_bytes([44; 32]);
    let mut bad = super::tests::known(&f, 78, 1, GrantState::ACTIVE)
        .decode()
        .unwrap();
    bad.id = grant_id(foreign, &[78; 32]).unwrap();
    let mut grant = decode_canonical_body::<Grant>(bad.payload.as_slice()).unwrap();
    grant.id = bad.id;
    bad.payload = BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap();
    let mut updates = vec![
        CanonicalBytes::from_value(&bad).unwrap(),
        super::tests::known(&f, 79, 1, GrantState::ACTIVE),
    ];
    updates.sort_by_key(|value| value.decode().unwrap().id);
    let reply = f
        .store
        .grant_batch(
            f.actors.first().unwrap(),
            &f.context(0, 40),
            &GrantBatch {
                grants: BoundedVec::new(updates).unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
    assert!(
        reply
            .results
            .as_slice()
            .iter()
            .any(|row| row.decode().unwrap().state == GrantResultState::APPLIED)
    );
    assert!(
        reply
            .results
            .as_slice()
            .iter()
            .any(|row| row.decode().unwrap().state == GrantResultState::CONFLICT)
    );
    assert!(
        f.store
            .read(|tx| tables::raw_get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, bad.id)
            ))
            .unwrap()
            .is_none()
    );
    // A correctly derived ID with its binding missing cannot register either.
    let mut missing = super::tests::known(&f, 80, 1, GrantState::ACTIVE)
        .decode()
        .unwrap();
    missing.ext = AllocationBindingExtensions::default();
    let reply = f
        .store
        .grant_batch(
            f.actors.first().unwrap(),
            &f.context(0, 41),
            &GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&missing).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
    assert!(
        reply
            .results
            .as_slice()
            .iter()
            .all(|row| row.decode().unwrap().state == GrantResultState::CONFLICT)
    );
}
