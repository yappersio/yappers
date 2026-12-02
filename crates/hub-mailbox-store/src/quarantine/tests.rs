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
    assert!(row_fault(&StoreError::RowShape));
    assert!(
        !row_fault(&StoreError::Integrity),
        "a counter fault is the store's"
    );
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

/// Review: a corrupt counter (here the store-wide fence count) used to make
/// every valid expiry row fail with `Integrity`, and each was quarantined in
/// turn. A counter fault now stops the task for that turn and moves nothing.
#[test]
fn a_counter_fault_quarantines_no_valid_row() {
    let f = Fixture::new(1);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = crate::counters::global(tx)?;
            global.terminal_entries = 0;
            crate::counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
    let later = ClockSample {
        wall_ms: f.clock.wall_ms + 30 * 86_400_000,
        monotonic_ms: f.clock.monotonic_ms + 30 * 86_400_000,
    };
    for _ in 0..3 {
        assert!(matches!(
            f.store.sweep_expired_work(later),
            Err(StoreError::Integrity)
        ));
    }
    f.store
        .read(|tx| {
            assert!(tables::scan_prefix(tx, schema::QUARANTINE, b"", None, 8, 4096)?.is_empty());
            assert!(
                tables::raw_get(
                    tx,
                    schema::COPY_META,
                    CopyId::from_bytes([81; 32]).as_bytes()
                )?
                .is_some()
            );
            Ok(())
        })
        .unwrap();
}

/// After `MAX_QUARANTINE_STREAK` consecutive quarantines a task stops and
/// reports once, instead of moving a whole table aside.
#[test]
fn a_run_of_bad_rows_stops_the_task_and_reports() {
    let f = Fixture::new(1);
    f.store
        .write(f.clock, false, |tx, _| {
            for n in 0..40_u8 {
                tables::raw_put(tx, schema::EXPIRY, &[0, n], &[])?;
            }
            Ok(())
        })
        .unwrap()
        .into_outcome();
    let mut cursor = crate::MaintenanceCursor::default();
    let (mut quarantined, mut reports) = (0, 0);
    for _ in 0..40 * 4 {
        let turn = f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
        quarantined += turn.quarantined;
        reports += usize::from(turn.quarantine_stopped);
    }
    assert_eq!(quarantined, MAX_QUARANTINE_STREAK);
    assert_eq!(reports, 1);
}
