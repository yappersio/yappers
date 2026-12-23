//! Atomic CAS, quota, opaque-page, retirement and restart vectors against storage.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    fixtures::{get, publication, publish},
    pointer, policy,
};
use crate::{ClockSample, StoreError, counters, test_support::Fixture};
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBytes,
    mailbox::{
        provisioning::Plan,
        records::{MAX_RECORD_PAGE_BYTES, RecordKind},
        storage_types::counters::{AllocationUsage, GlobalUsage},
    },
};

#[test]
fn candidate_pages_survive_restart_and_exact_retries_never_double_charge() {
    let fixture = Fixture::new(1);
    let pages = vec![vec![1; MAX_RECORD_PAGE_BYTES], vec![2; 49]];
    let requests = publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &pages);
    let first = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 30),
            &requests[0],
        )
        .unwrap();
    assert!(!first.outcome().complete);
    let before = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    let fixture = fixture.reopen();
    let duplicate = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 31),
            &requests[0],
        )
        .unwrap();
    assert!(!duplicate.outcome().complete);
    let after = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(before.record_bytes, after.record_bytes);
    let final_page = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 32),
            &requests[1],
        )
        .unwrap();
    assert!(final_page.outcome().complete);
    assert_eq!(
        get(&fixture, RecordKind::RECOVERY, None, 1)
            .unwrap()
            .page
            .as_slice(),
        pages[1]
    );
    let completed_retry = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 33),
            &requests[0],
        )
        .unwrap();
    assert!(completed_retry.outcome().complete);
    let mut conflict = requests[0].clone();
    conflict.page = BoundedBytes::new(vec![3; MAX_RECORD_PAGE_BYTES]).unwrap();
    assert!(matches!(
        fixture.store.record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 34),
            &conflict
        ),
        Err(StoreError::Conflict)
    ));
}

#[test]
fn failed_digest_and_competing_candidates_preserve_current_and_reservations() {
    let fixture = Fixture::new(1);
    publish(
        &fixture,
        &publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]),
    );
    let mut bad = publication(
        &fixture,
        RecordKind::RECOVERY,
        2,
        2,
        Some([1; 32]),
        &[vec![2; 49]],
    )
    .remove(0);
    bad.page = BoundedBytes::new(vec![3; 49]).unwrap();
    let before = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert!(matches!(
        fixture.store.record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 30),
            &bad
        ),
        Err(StoreError::Malformed)
    ));
    let after = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(before.record_bytes, after.record_bytes);
    assert_eq!(
        get(&fixture, RecordKind::RECOVERY, None, 0)
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        [1; 32]
    );
    let candidate = publication(
        &fixture,
        RecordKind::RECOVERY,
        3,
        2,
        Some([1; 32]),
        &[vec![4; MAX_RECORD_PAGE_BYTES], vec![5; 49]],
    );
    let committed = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 31),
            &candidate[0],
        )
        .unwrap();
    assert!(!committed.outcome().complete);
    let competing = publication(
        &fixture,
        RecordKind::RECOVERY,
        4,
        3,
        Some([1; 32]),
        &[vec![6; 49]],
    );
    assert!(matches!(
        fixture.store.record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 32),
            &competing[0]
        ),
        Err(StoreError::RetryLater)
    ));
    let stale_cas = publication(
        &fixture,
        RecordKind::ACCOUNT_AUTHORITY,
        5,
        1,
        Some([9; 32]),
        &[vec![0; 40]],
    );
    assert!(matches!(
        fixture.store.record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 33),
            &stale_cas[0]
        ),
        Err(StoreError::Conflict)
    ));
}

#[test]
fn authority_cache_cap_evicts_oldest_retired_without_interpreting_ciphertext() {
    let mut plan = Plan::DEFAULT_CERTIFICATE;
    plan.authority_max_snapshots = 2;
    let fixture = Fixture::with_plan(1, plan);
    for id in 1_u8..=4 {
        let previous = if id == 1 { None } else { Some([id - 1; 32]) };
        // Arbitrary opaque ciphertext: the remote store does not inspect cards.
        publish(
            &fixture,
            &publication(
                &fixture,
                RecordKind::ACCOUNT_AUTHORITY,
                id,
                u64::from(id),
                previous,
                &[vec![id; 40]],
            ),
        );
    }
    assert!(matches!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, Some([1; 32]), 0),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, Some([2; 32]), 0),
        Err(StoreError::NotFound)
    ));
    assert!(get(&fixture, RecordKind::ACCOUNT_AUTHORITY, Some([3; 32]), 0).is_ok());
    assert_eq!(
        get(&fixture, RecordKind::ACCOUNT_AUTHORITY, None, 0)
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        [4; 32]
    );
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.authority_snapshots, 2);
}

#[test]
fn stalled_candidate_reclaims_all_reservation_without_losing_current() {
    let fixture = Fixture::new(1);
    publish(
        &fixture,
        &publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]),
    );
    let baseline = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap()
        .record_bytes;
    let candidate = publication(
        &fixture,
        RecordKind::RECOVERY,
        2,
        2,
        Some([1; 32]),
        &[vec![2; MAX_RECORD_PAGE_BYTES], vec![3; 49]],
    );
    let committed = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 30),
            &candidate[0],
        )
        .unwrap();
    assert!(!committed.outcome().complete);
    let later = ClockSample {
        wall_ms: fixture.clock.wall_ms + policy::DAY_MS,
        monotonic_ms: fixture.clock.monotonic_ms + policy::DAY_MS,
    };
    fixture.store.cleanup_records(later).unwrap().into_outcome();
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.record_bytes, baseline);
    assert_eq!(usage.record_candidates, 0);
    assert!(
        fixture
            .store
            .read(|tx| pointer(tx, fixture.allocation, RecordKind::RECOVERY))
            .unwrap()
            .candidate
            .is_none()
    );
    assert_eq!(
        get(&fixture, RecordKind::RECOVERY, None, 0)
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        [1; 32]
    );
}

#[test]
fn declared_combined_budget_is_checked_before_accepting_first_page() {
    let fixture = Fixture::new(1);
    publish(
        &fixture,
        &publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]),
    );
    let mut request = publication(
        &fixture,
        RecordKind::RECOVERY,
        2,
        2,
        Some([1; 32]),
        &[vec![2; MAX_RECORD_PAGE_BYTES]],
    )
    .remove(0);
    let mut head = request.head.decode().unwrap();
    head.total_bytes = Plan::DEFAULT_CERTIFICATE.recovery_budget_bytes;
    head.page_count = head
        .total_bytes
        .div_ceil(u32::try_from(MAX_RECORD_PAGE_BYTES).unwrap());
    head = fixture.slot_keys[0]
        .sign_record_head(fixture.store.config().store_id, fixture.allocation, head)
        .unwrap();
    request.head = CanonicalBytes::from_value(&head).unwrap();
    assert!(matches!(
        fixture.store.record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 30),
            &request
        ),
        Err(StoreError::Quota)
    ));
    assert!(
        fixture
            .store
            .read(|tx| pointer(tx, fixture.allocation, RecordKind::RECOVERY))
            .unwrap()
            .candidate
            .is_none()
    );
}

/// MS-1: a head that declares a large record reserves only its head; the
/// rest is reserved page by page as the bytes arrive.
#[test]
fn a_candidate_reserves_the_bytes_it_received_not_the_bytes_it_declared() {
    let fixture = Fixture::new(1);
    let usage = |fixture: &Fixture| {
        fixture
            .store
            .read(|tx| counters::allocation_usage(tx, fixture.allocation))
            .unwrap()
            .record_bytes
    };
    let baseline = usage(&fixture);
    let pages = vec![
        vec![1; MAX_RECORD_PAGE_BYTES],
        vec![2; MAX_RECORD_PAGE_BYTES],
        vec![3; 49],
    ];
    let requests = publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &pages);
    let first = fixture
        .store
        .record_put(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 30),
            &requests[0],
        )
        .unwrap();
    assert!(!first.outcome().complete);
    let one_page = policy::HEAD_CHARGE + MAX_RECORD_PAGE_BYTES as u64 + policy::PAGE_CHARGE;
    assert_eq!(usage(&fixture) - baseline, one_page);
    let head = requests[0].head.decode().unwrap();
    assert!(
        policy::charge(&head).unwrap() > one_page,
        "far less than declared"
    );
    for (index, request) in requests.iter().enumerate().skip(1) {
        fixture
            .store
            .record_put(
                fixture.clock,
                &fixture.actors[0],
                &fixture.context(0, 31 + u8::try_from(index).unwrap()),
                request,
            )
            .unwrap()
            .into_outcome();
    }
    // Complete, the record is charged exactly what its head declared.
    assert_eq!(usage(&fixture) - baseline, policy::charge(&head).unwrap());
}

/// A record store of 1,000 KiB: the pressure line is at 800 KiB.
fn small_records() -> Fixture {
    Fixture::with_config(1, |config| {
        config.record_bytes = config.request_pool_bytes + 1_000 * 1024;
    })
}

fn budget(
    f: &Fixture,
    added: u64,
    credit: u64,
    global: &GlobalUsage,
    own: &AllocationUsage,
) -> crate::Result<()> {
    f.store
        .write(f.clock, false, |tx, _| {
            policy::global_budget(tx, f.allocation, added, credit, global, own)
        })
        .map(|commit| commit.into_outcome())
}

/// Empty Sybil allocations hold no record bytes, so they are no holders and
/// never shrink a real account's share; with room anyone publishes.
#[test]
fn empty_allocations_do_not_dilute_the_record_fair_share() {
    let f = small_records();
    let mut global = GlobalUsage::empty();
    global.allocations = 1_000_000;
    global.record_bytes = 700 * 1024;
    // A million empty allocations hold no record bytes: no pressure.
    let own = AllocationUsage::empty();
    budget(&f, 90 * 1024, 0, &global, &own).unwrap();
}

/// SRV-03 / MB-1: under pressure an unestablished allocation is refused
/// first; an established one keeps publishing up to the budget itself (a
/// 48 MiB recovery record is not held to a small floor), and a replacement's
/// temporary overlap is credited against the wall.
#[test]
fn under_pressure_records_go_to_established_allocations() {
    let f = small_records();
    let mut global = GlobalUsage::empty();
    global.record_bytes = 850 * 1024;
    let mut own = AllocationUsage::empty();
    own.record_bytes = 450 * 1024;
    assert!(matches!(
        budget(&f, 10 * 1024, 0, &global, &own),
        Err(StoreError::RetryLater)
    ));
    f.establish();
    budget(&f, 140 * 1024, 0, &global, &own).unwrap();
    // Near the wall: a same-size replacement fits with its credit; growth
    // past the budget does not.
    global.record_bytes = 990 * 1024;
    budget(&f, 64 * 1024, 64 * 1024, &global, &own).unwrap();
    assert!(matches!(
        budget(&f, 64 * 1024, 0, &global, &own),
        Err(StoreError::Full)
    ));
}

/// A young account holds at most 8 MiB of records, and past the pressure line still what
/// restores an average account, while an established one keeps growing.
#[test]
fn young_accounts_cannot_carry_the_records_to_the_pressure_line() {
    const MIB: u64 = 1024 * 1024;
    let f = Fixture::with_config(1, |config| {
        config.record_bytes = config.request_pool_bytes + 100 * MIB;
    });
    let mut global = GlobalUsage::empty();
    let mut own = AllocationUsage::empty();
    own.record_bytes = 7 * MIB;
    global.record_bytes = 7 * MIB;
    budget(&f, MIB, 0, &global, &own).unwrap();
    assert!(matches!(
        budget(&f, 2 * MIB, 0, &global, &own),
        Err(StoreError::RetryLater)
    ));
    global.record_bytes = 85 * MIB;
    own.record_bytes = 0;
    budget(&f, 256 * 1024, 0, &global, &own).unwrap();
    assert!(matches!(
        budget(&f, 300 * 1024, 0, &global, &own),
        Err(StoreError::RetryLater)
    ));
    f.establish();
    own.record_bytes = 7 * MIB;
    global.record_bytes = 55 * MIB;
    budget(&f, 10 * MIB, 0, &global, &own).unwrap();
}
