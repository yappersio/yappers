//! Maintenance hints are bounded and never let one malformed namespace stop a pass.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{grants::usage_key, test_support::Fixture};
use hub_core::mailbox_next::storage_types::control_rows::ControlUsage;

fn dirty(f: &Fixture) -> [u8; 32] {
    f.store
        .write(f.clock, false, |tx, _| {
            let key = usage_key(f.allocation);
            let mut usage: ControlUsage = tables::get(tx, schema::USAGE, &key)?.unwrap();
            let expected = usage.digest.unwrap();
            usage.digest = None;
            usage.digest_generation += 1;
            tables::put(tx, schema::USAGE, &key, &usage)?;
            Ok(expected)
        })
        .unwrap()
        .into_outcome()
}

#[test]
fn bounded_hints_coalesce_and_real_dirty_digest_finishes_between_turns() {
    let mut bounded = MaintenanceCursor::default();
    for id in 1..=32 {
        assert!(bounded.hint(AllocationId::from_bytes([id; 32])));
    }
    assert!(bounded.hint(AllocationId::from_bytes([1; 32])));
    assert!(!bounded.hint(AllocationId::from_bytes([33; 32])));
    let f = Fixture::new(1);
    let expected = dirty(&f);
    let mut cursor = MaintenanceCursor::default();
    assert!(cursor.hint(f.allocation));
    assert!(cursor.has_pending());
    for _ in 0..4 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert!(!cursor.has_pending());
    assert_eq!(
        f.store
            .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
            .unwrap(),
        expected
    );
}

#[test]
fn malformed_allocation_key_does_not_pin_the_round_robin_scan() {
    let f = Fixture::new(1);
    let expected = dirty(&f);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::ALLOCATIONS, &[0], &[0])
        })
        .unwrap()
        .into_outcome();
    let mut cursor = MaintenanceCursor::default();
    let mut errors = 0;
    for _ in 0..8 {
        let result = f.store.maintenance_turn(f.clock, &mut cursor);
        if result.is_err() {
            assert!(matches!(result, Err(StoreError::Integrity)));
            errors += 1;
        }
    }
    assert_eq!(errors, 1);
    assert_eq!(
        f.store
            .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
            .unwrap(),
        expected
    );
}

#[test]
fn corrupt_digest_job_releases_capacity_for_another_allocation() {
    let f = Fixture::new(1);
    dirty(&f);
    f.store
        .write(f.clock, false, |tx, _| {
            let key = [f.allocation.as_bytes().as_slice(), &[255; 18]].concat();
            tables::raw_put(tx, schema::GRANT_ORDER, &key, &[])
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store.maintain_grant_digest(f.clock, f.allocation),
        Err(StoreError::Integrity)
    ));
    assert!(
        f.store
            .maintain_grant_digest(f.clock, AllocationId::from_bytes([9; 32]))
            .unwrap()
    );
}

mod fairness;
