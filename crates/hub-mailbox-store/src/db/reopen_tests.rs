//! Reserve refusal stays outside redb; an actual failed file write needs a reopen.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{capacity::BackendEvent, test_support::Fixture};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[test]
fn reserve_shortage_does_not_poison_either_database() {
    let available = Arc::new(AtomicU64::new(u64::MAX));
    let probe = Arc::clone(&available);
    let f = Fixture::with_config(1, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    available.store(0, Ordering::SeqCst);
    assert!(
        f.store
            .write(f.clock, false, |tx, _| {
                tx.mark_control_growth()?;
                tables::raw_put(tx, schema::META, b"reserve", b"refused")
            })
            .is_err()
    );
    {
        let _writer = f.store.lock_writer().unwrap();
        assert!(
            f.store
                .ledger_write_locked(f.clock, false, |tx, _| {
                    tx.mark_control_growth()?;
                    tables::raw_put(tx, schema::META, b"reserve", b"refused")
                })
                .is_err()
        );
    }
    assert!(!f.store.needs_reopen());
    available.store(u64::MAX, Ordering::SeqCst);
    f.store
        .write(f.clock, false, |tx, _| {
            tx.mark_control_growth()?;
            tables::raw_put(tx, schema::META, b"reserve", b"accepted")
        })
        .unwrap()
        .into_outcome();
}

#[test]
fn actual_io_failure_reopens_without_losing_admission_or_reporting_failed_writes() {
    let mut f = Fixture::new(1);
    let incarnation = f.store.incarnation();
    let stats = f.store.statistics().unwrap();
    f.store
        .message_disk
        .set_fault_hook(Some(Arc::new(|event| {
            if event == BackendEvent::BeforeWrite {
                Err(std::io::Error::other("injected disk failure"))
            } else {
                Ok(())
            }
        })))
        .unwrap();
    assert!(
        f.store
            .write(f.clock, false, |tx, _| {
                tables::raw_put(tx, schema::META, b"failed-write", b"never-accepted")
            })
            .is_err()
    );
    assert!(f.store.needs_reopen());
    f.store.message_disk.set_fault_hook(None).unwrap();
    f.store = f.store.reopen(f.clock).unwrap();
    assert!(!f.store.needs_reopen());
    assert_eq!(f.store.incarnation(), incarnation);
    assert_eq!(f.store.statistics().unwrap().allocations, stats.allocations);
    assert!(
        f.store
            .read(|read| tables::raw_get(read, schema::META, b"failed-write"))
            .unwrap()
            .is_none()
    );
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::META, b"after-reopen", b"accepted")
        })
        .unwrap()
        .into_outcome();
}

/// SRV-11: a panic while the writer is held poisons it. Every later write
/// refuses, so the store must report it for the host to stop and restart.
#[test]
#[allow(clippy::panic)]
fn a_panic_under_the_writer_reports_the_store_poisoned() {
    let f = Fixture::new(1);
    assert!(!f.store.poisoned());
    let store = &f.store;
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _writer = store.lock_writer().unwrap();
        panic!("dependency panic while the writer is held");
    }));
    assert!(panicked.is_err());
    assert!(matches!(
        f.store.write(f.clock, false, |_, _| Ok(())),
        Err(StoreError::Poisoned)
    ));
    assert!(f.store.poisoned(), "the host must see the poisoned writer");
}
