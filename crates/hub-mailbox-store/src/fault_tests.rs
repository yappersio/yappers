//! Filesystem failures never release successful group outcomes or destroy the image.

#![allow(clippy::unwrap_used)]

use crate::{
    StoreError, capacity::BackendEvent, counters, data, group::tests::put, schema, tables,
    test_hooks::CommitPoint, test_support::Fixture,
};
use hub_core::mailbox_next::{copy::SizeClass, error::ErrorCode, ids::CopyId};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

#[test]
fn fatal_io_in_a_later_member_aborts_all_prior_staged_successes() {
    let mut fixture = Fixture::new(1);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    fixture.store.test_hook = Some(Arc::new(move |point| {
        if point == CommitPoint::BeforeGroupMember && hook_calls.fetch_add(1, Ordering::SeqCst) == 1
        {
            return Err(io::Error::other("injected input disk failure"));
        }
        Ok(())
    }));
    let ready = [
        put(&fixture, 81, SizeClass::KIB_1),
        put(&fixture, 82, SizeClass::KIB_1),
        put(&fixture, 83, SizeClass::KIB_1),
    ];
    assert!(matches!(
        fixture.store.commit_group(fixture.clock, &ready),
        Err(StoreError::Io(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    fixture.store.test_hook = None;
    assert_eq!(
        fixture
            .store
            .read(|tx| Ok(counters::global(tx)?.terminal_entries))
            .unwrap(),
        0
    );
}

#[test]
fn failed_real_flush_never_returns_commit_and_reopen_has_complete_or_absent_state() {
    for event in [BackendEvent::BeforeWrite, BackendEvent::BeforeSync] {
        let fixture = Fixture::new(1);
        let fail = AtomicBool::new(true);
        fixture
            .store
            .message_disk
            .set_fault_hook(Some(Arc::new(move |found| {
                if found == event && fail.swap(false, Ordering::SeqCst) {
                    Err(io::Error::other("injected file failure"))
                } else {
                    Ok(())
                }
            })))
            .unwrap();
        assert!(
            fixture
                .store
                .commit_group(fixture.clock, &[put(&fixture, 84, SizeClass::KIB_1)])
                .is_err()
        );
        fixture.store.message_disk.set_fault_hook(None).unwrap();
        let fixture = fixture.reopen();
        fixture
            .store
            .read(|tx| {
                let retained =
                    data::retained(tx, CopyId::from_bytes([84; 32]), fixture.clock.wall_ms)?;
                assert_eq!(counters::global(tx)?.terminal_entries, u64::from(retained));
                assert_eq!(
                    tables::raw_get(tx, schema::COPY_BODIES, &[84; 32])?.is_some(),
                    retained
                );
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn actual_redb_control_write_cannot_consume_the_inbox_physical_reserve() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = Arc::clone(&free);
    let fixture = Fixture::with_config(1, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    free.store(1024, Ordering::SeqCst);
    let result = fixture.store.write(fixture.clock, true, |tx, _| {
        tables::raw_put(
            tx,
            schema::RECORD_PAGES,
            b"synthetic-headroom-probe",
            &[7; 4096],
        )
    });
    let error = result.err().unwrap();
    assert_eq!(error.code(), ErrorCode::STORE_FULL);
    free.store(64 * 1024 * 1024 * 1024, Ordering::SeqCst);
    let fixture = fixture.reopen();
    assert!(
        fixture
            .store
            .read(|tx| tables::raw_get(tx, schema::RECORD_PAGES, b"synthetic-headroom-probe"))
            .unwrap()
            .is_none()
    );
}
