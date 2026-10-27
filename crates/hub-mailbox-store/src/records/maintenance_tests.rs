//! Retirement floors and partial physical cleanup persist across normal restarts.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    fixtures::{get, publication, publish},
    policy,
};
use crate::{ClockSample, StoreError, counters, schema, tables, test_support::Fixture};
use hub_core::mailbox_next::{
    provisioning::Plan,
    records::{MAX_RECORD_PAGE_BYTES, RecordKind},
    storage_types::{record_rows::RecordGcRow, retirement::RetiredAuthorityRecord},
};

#[test]
fn retirement_day_removes_old_authority_but_never_expires_latest() {
    let fixture = Fixture::new(1);
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            1,
            1,
            None,
            &[vec![1; 40]],
        ),
    );
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            2,
            2,
            Some([1; 32]),
            &[vec![2; 40]],
        ),
    );
    let key = schema::record_key(fixture.allocation, RecordKind::ACCOUNT_AUTHORITY, &[1; 32]);
    let retired: RetiredAuthorityRecord = fixture
        .store
        .read(|tx| Ok(tables::get(tx, schema::RECORD_RETIRED, &key)?.unwrap()))
        .unwrap();
    let wall_ms = u64::from(retired.retire_after_day) * policy::DAY_MS;
    let later = ClockSample {
        wall_ms,
        monotonic_ms: fixture.clock.monotonic_ms + wall_ms - fixture.clock.wall_ms,
    };
    let removed = fixture.store.cleanup_records(later).unwrap();
    assert!(*removed.outcome() > 0);
    assert!(matches!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, Some([1; 32]), 0),
        Err(StoreError::NotFound)
    ));
    assert_eq!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, None, 0)
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        [2; 32]
    );
}

#[test]
fn partial_gc_retains_charge_until_restart_safe_physical_release() {
    let mut plan = Plan::DEFAULT_CERTIFICATE;
    plan.authority_max_snapshots = 2;
    let fixture = Fixture::with_plan(1, plan);
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            1,
            1,
            None,
            &vec![vec![1; MAX_RECORD_PAGE_BYTES]; 5],
        ),
    );
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            2,
            2,
            Some([1; 32]),
            &[vec![2; 40]],
        ),
    );
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            3,
            3,
            Some([2; 32]),
            &[vec![3; 40]],
        ),
    );
    let key = schema::record_key(fixture.allocation, RecordKind::ACCOUNT_AUTHORITY, &[1; 32]);
    let garbage: RecordGcRow = fixture
        .store
        .read(|tx| Ok(tables::get(tx, schema::RECORD_GC, &key)?.unwrap()))
        .unwrap();
    assert_eq!(garbage.next_page, 4);
    assert!(garbage.remaining_charge > MAX_RECORD_PAGE_BYTES as u64);
    let before = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap()
        .record_bytes;
    let fixture = fixture.reopen();
    let removed = fixture.store.cleanup_records(fixture.clock).unwrap();
    assert!(*removed.outcome() > 0);
    let after = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap()
        .record_bytes;
    assert_eq!(before - after, garbage.remaining_charge);
    assert!(
        fixture
            .store
            .read(|tx| Ok(tables::raw_get(tx, schema::RECORD_GC, &key)?.is_none()))
            .unwrap()
    );
    assert!(get(&fixture, RecordKind::ACCOUNT_AUTHORITY, Some([2; 32]), 0).is_ok());
    assert_eq!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, None, 0)
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        [3; 32]
    );
}

#[test]
fn truncated_candidate_and_gc_head_are_integrity_failures() {
    for corrupt_gc_head in [false, true] {
        let fixture = Fixture::new(1);
        let key = schema::record_key(fixture.allocation, RecordKind::RECOVERY, &[1; 32]);
        fixture
            .store
            .write(fixture.clock, false, |tx, _| {
                if corrupt_gc_head {
                    tables::raw_put(tx, schema::RECORD_GC, &key, &[0])?;
                    tables::raw_put(tx, schema::RECORD_HEADS, &key, &[0])
                } else {
                    tables::raw_put(tx, schema::RECORD_CANDIDATES, &key, &[0])
                }
            })
            .unwrap()
            .into_outcome();
        assert!(matches!(
            fixture.store.cleanup_records(fixture.clock),
            Err(StoreError::Integrity)
        ));
        assert_eq!(
            fixture
                .store
                .read(|tx| tables::raw_get(
                    tx,
                    if corrupt_gc_head {
                        schema::RECORD_HEADS
                    } else {
                        schema::RECORD_CANDIDATES
                    },
                    &key
                ))
                .unwrap()
                .unwrap(),
            vec![0]
        );
    }
}
