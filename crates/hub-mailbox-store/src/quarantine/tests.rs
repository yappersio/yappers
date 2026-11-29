//! SRV-07: one unreadable expiry row is moved aside; expiry keeps running.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{
    ClockSample,
    put::tests::{copy_request, submit},
    test_support::Fixture,
};
use hub_core::mailbox::{copy::Wake, ids::CopyId};

#[test]
fn a_malformed_expiry_row_is_quarantined_and_expiry_continues() {
    let f = Fixture::new(1);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    // A malformed index key that sorts first: deadline 0, wrong length.
    let bad = [0_u8; 20];
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::EXPIRY, &bad, &[])
        })
        .unwrap()
        .into_outcome();
    let later = ClockSample {
        wall_ms: f.clock.wall_ms + 30 * 86_400_000,
        monotonic_ms: f.clock.monotonic_ms + 30 * 86_400_000,
    };
    let first = f.store.sweep_expired_work(later).unwrap();
    assert_eq!(first.quarantined, 1);
    assert!(first.more_due_work);
    let second = f.store.sweep_expired_work(later).unwrap();
    assert_eq!(second.quarantined, 0);
    assert_eq!(
        second.expired_items, 1,
        "the real copy expires past the bad row"
    );
    f.store
        .read(|tx| {
            assert!(tables::raw_get(tx, schema::EXPIRY, &bad)?.is_none());
            assert!(
                tables::raw_get(
                    tx,
                    schema::COPY_META,
                    CopyId::from_bytes([81; 32]).as_bytes()
                )?
                .is_none()
            );
            let moved = tables::scan_prefix(tx, schema::QUARANTINE, b"", None, 8, 4096)?;
            assert_eq!(moved.len(), 1);
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_store_failure_is_never_taken_for_a_row_fault() {
    assert!(row_fault(&StoreError::Integrity));
    assert!(!row_fault(&StoreError::Clock));
    assert!(!row_fault(&StoreError::Poisoned));
    assert!(!row_fault(&StoreError::Full));
}

/// SRV-07 (phase coupling): a malformed rate-counter key used to fail every
/// cleanup turn riding the expiry phase (counter sweep, unactivated
/// reclaim). A counter is disposable, so the sweep now removes it.
#[test]
fn a_malformed_counter_key_is_swept_instead_of_stopping_cleanup() {
    let f = Fixture::new(1);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::RATES, &[0xb1], &[])
        })
        .unwrap()
        .into_outcome();
    f.store.limits_turn(f.clock).unwrap();
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::RATES, &[0xb1]))
            .unwrap()
            .is_none()
    );
}
