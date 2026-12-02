//! Compaction refuses semantic corruption even when exact byte copying would succeed.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    ClockSample, counters,
    group::tests::put,
    put::Placement,
    records::fixtures::{publication, publish},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBytes,
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        ids::{CopyId, GrantId},
        records::{MAX_RECORD_PAGE_BYTES, RecordKind},
        storage_types::{
            control_rows::ControlUsage, data_rows::PoolKind, record_rows::RecordPointerRow,
            slots::SlotRecord,
        },
    },
};

const DAY_MS: u64 = 86_400_000;

fn rich_fixture() -> Fixture {
    let f = Fixture::new(2);
    let outcomes = f
        .store
        .commit_group(
            f.clock,
            &[
                put(&f, 171, SizeClass::KIB_1),
                put(&f, 172, SizeClass::KIB_1),
            ],
        )
        .unwrap()
        .into_outcome();
    assert!(outcomes.iter().all(Result::is_ok));
    publish(
        &f,
        &publication(&f, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]),
    );
    for (id, previous) in [(2, None), (3, Some([2; 32]))] {
        publish(
            &f,
            &publication(
                &f,
                RecordKind::ACCOUNT_AUTHORITY,
                id,
                u64::from(id),
                previous,
                &[vec![id; 40]],
            ),
        );
    }
    let candidate = publication(
        &f,
        RecordKind::RECOVERY,
        4,
        2,
        Some([1; 32]),
        &[vec![4; MAX_RECORD_PAGE_BYTES], vec![5; 49]],
    );
    f.store
        .record_put(f.clock, &f.actors[0], &f.context(0, 42), &candidate[0])
        .unwrap()
        .into_outcome();
    f
}

#[test]
fn semantic_verification_accepts_custody_retired_records_and_partial_candidates() {
    let f = rich_fixture();
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
    let backup = f.dir.path().join("verified-backup");
    let report = f.store.compact_stopped(&backup).unwrap();
    assert!(report.backup_message.exists());
    assert!(report.backup_ledger.exists());
}

#[test]
fn an_abandoned_partial_candidate_remains_reconcilable() {
    let f = Fixture::new(1);
    let pages = vec![vec![1; 40]; 18];
    let candidate = publication(&f, RecordKind::ACCOUNT_AUTHORITY, 1, 1, None, &pages);
    f.store
        .record_put(f.clock, &f.actors[0], &f.context(0, 43), &candidate[0])
        .unwrap()
        .into_outcome();
    let later = ClockSample {
        wall_ms: f.clock.wall_ms + DAY_MS,
        monotonic_ms: f.clock.monotonic_ms + DAY_MS,
    };
    let next = publication(
        &f,
        RecordKind::ACCOUNT_AUTHORITY,
        2,
        2,
        None,
        &[vec![2; 40]],
    );
    assert!(matches!(
        f.store
            .record_put(later, &f.actors[0], &f.context(0, 44), &next[0]),
        Err(StoreError::RetryLater)
    ));
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
}

#[test]
fn cleanup_of_an_abandoned_partial_candidate_reclaims_its_exact_reservation() {
    let f = Fixture::new(1);
    let pages = vec![vec![1; 40]; 18];
    let candidate = publication(&f, RecordKind::ACCOUNT_AUTHORITY, 1, 1, None, &pages);
    f.store
        .record_put(f.clock, &f.actors[0], &f.context(0, 45), &candidate[0])
        .unwrap()
        .into_outcome();
    let later = ClockSample {
        wall_ms: f.clock.wall_ms + DAY_MS,
        monotonic_ms: f.clock.monotonic_ms + DAY_MS,
    };
    let cleaned = f.store.cleanup_records(later).unwrap();
    assert_eq!(*cleaned.outcome(), 1);
    let usage = f
        .store
        .read(|tx| counters::allocation_usage(tx, f.allocation))
        .unwrap();
    assert_eq!(usage.record_bytes, 0);
    assert_eq!(usage.record_candidates, 0);
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
}

#[test]
fn missing_body_bad_pending_counts_usage_digest_and_record_pointer_refuse_verification() {
    for corruption in 0..5 {
        let f = rich_fixture();
        f.store
            .write(f.clock, false, |tx, _| {
                match corruption {
                    0 => {
                        tables::remove(tx, schema::COPY_BODIES, &[171; 32])?;
                    }
                    1 => {
                        let slot: SlotRecord = tables::get(
                            tx,
                            schema::SLOTS,
                            &schema::slot_key(f.allocation, f.slots[0]),
                        )?
                        .unwrap();
                        crate::slot_counts::repair(
                            tx,
                            f.allocation,
                            f.slots[0],
                            slot.bitmap_position,
                            99,
                        )?;
                    }
                    2 => {
                        let mut usage = counters::allocation_usage(tx, f.allocation)?;
                        usage.resident_bytes += 1;
                        counters::put_allocation_usage(tx, f.allocation, &usage)?;
                    }
                    3 => {
                        let key = crate::grants::usage_key(f.allocation);
                        let mut usage: ControlUsage =
                            tables::get(tx, schema::USAGE, &key)?.unwrap();
                        usage.digest = Some([0; 32]);
                        tables::put(tx, schema::USAGE, &key, &usage)?;
                    }
                    _ => {
                        let key = schema::record_prefix(f.allocation, RecordKind::RECOVERY);
                        let mut pointer: RecordPointerRow =
                            tables::get(tx, schema::RECORD_POINTERS, &key)?.unwrap();
                        pointer.current = Some([99; 32]);
                        tables::put(tx, schema::RECORD_POINTERS, &key, &pointer)?;
                    }
                }
                Ok(())
            })
            .unwrap()
            .into_outcome();
        let backup = f.dir.path().join("must-not-certify");
        assert!(matches!(
            f.store.compact_stopped(&backup),
            Err(StoreError::Integrity)
        ));
        assert!(!backup.join("messages.redb").exists());
    }
}

#[test]
fn opaque_critical_rows_remain_intact_and_are_not_claimed_semantically_verified() {
    let f = Fixture::new(1);
    let key = schema::slot_key(f.allocation, f.slots[0]);
    let exact = f
        .store
        .write(f.clock, false, |tx, _| {
            let mut bytes = tables::raw_get(tx, schema::SLOTS, &key)?.unwrap();
            bytes.extend_from_slice(&[3, 3, 1, 9]);
            tables::raw_put(tx, schema::SLOTS, &key, &bytes)?;
            Ok(bytes)
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()),
        Err(StoreError::Unsupported)
    ));
    assert_eq!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::SLOTS, &key))
            .unwrap()
            .unwrap(),
        exact
    );
}

#[test]
fn pressure_exposes_real_file_and_allocator_measurements_without_a_commit() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let f = Fixture::new(1);
    let commits = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&commits);
    f.store
        .message_disk
        .set_fault_hook(Some(Arc::new(move |event| {
            if event == crate::capacity::BackendEvent::AfterSync {
                observed.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })))
        .unwrap();
    let (message, ledger) = f.store.compaction_pressure().unwrap();
    assert_eq!(
        message.physical_bytes,
        std::fs::metadata(f.message_path()).unwrap().len()
    );
    for pressure in [message, ledger] {
        assert!(pressure.physical_bytes > 0);
        assert!(pressure.page_size > 0);
        assert!(pressure.allocated_pages > 0);
        assert!(pressure.occupancy_basis_points <= 10_000);
    }
    assert_eq!(commits.load(Ordering::SeqCst), 0);
}

#[test]
fn a_nonzero_grant_usage_without_any_resident_copy_refuses_verification() {
    let f = Fixture::new(1);
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
    f.store
        .write(f.clock, false, |tx, _| {
            let mut usage = crate::quota::empty_usage();
            usage.items = 1;
            usage.bytes = crate::quota::RESIDENT_OVERHEAD;
            tables::put(
                tx,
                schema::USAGE,
                &crate::quota::Scope::Grant(f.grant_id).key(),
                &usage,
            )
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()),
        Err(StoreError::Integrity)
    ));
}

#[test]
fn an_orphan_evictable_index_cannot_be_certified_even_with_matching_totals() {
    let f = Fixture::new(1);
    f.store
        .write(f.clock, false, |tx, _| {
            let mut key = crate::quota::Scope::Allocation(f.allocation).key();
            key.extend_from_slice(&[0; 44]);
            tables::raw_put(tx, schema::EVICTABLE, &key, &[])
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()),
        Err(StoreError::Integrity)
    ));
}

/// Admits one real public pool row directly, bypassing only its work gate.
fn admit_public(f: &Fixture, id: u8) -> [u8; 32] {
    let sender = [id; 32];
    let copy = Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([id; 32]),
            grant_id: GrantId::from_bytes([9; 16]),
            epoch: 1,
            not_after: f.clock.wall_ms + 3_600_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [3; 32],
        ciphertext: BoundedBytes::new(vec![id; 4096]).unwrap(),
        ext: Default::default(),
    };
    let frozen = CanonicalBytes::<Copy, 278_762>::from_value(&copy).unwrap();
    f.store
        .write(f.clock, true, |tx, now| {
            let plan = f.roster.plan.decode().unwrap();
            f.store
                .admit_copy_tx(
                    tx,
                    &frozen,
                    Placement {
                        allocation: f.allocation,
                        plan: &plan,
                        epoch: 1,
                        author_slot: None,
                        grant: None,
                        pool: PoolKind::PUBLIC,
                        sender: Some(sender),
                        writer: None,
                    },
                    now,
                )
                .map(|_| ())
        })
        .unwrap()
        .into_outcome();
    sender
}

/// A pool row and its exact sender index are both required: a missing forward
/// entry or an orphan reverse entry refuses certification.
#[test]
fn a_pool_request_needs_its_exact_sender_index_in_both_directions() {
    let f = Fixture::new(1);
    admit_public(&f, 1);
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
    let key = f
        .store
        .read(|tx| {
            let rows = tables::scan_prefix(tx, schema::RATES, &[0xba], None, 8, 4096)?;
            Ok(rows.into_iter().map(|(key, _)| key).collect::<Vec<_>>())
        })
        .unwrap();
    assert_eq!(key.len(), 1);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::delete(tx, schema::RATES, &key[0])
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()),
        Err(StoreError::Integrity)
    ));
    let g = Fixture::new(1);
    admit_public(&g, 1);
    let orphan = g
        .store
        .read(|tx| {
            let rows = tables::scan_prefix(tx, schema::RATES, &[0xba], None, 8, 4096)?;
            Ok(rows.into_iter().map(|(key, _)| key).collect::<Vec<_>>())
        })
        .unwrap()
        .pop()
        .unwrap();
    let mut orphan = orphan;
    orphan[78..110].copy_from_slice(&[0xee; 32]);
    g.store
        .write(g.clock, false, |tx, _| {
            tables::raw_put(tx, schema::RATES, &orphan, &[])
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        reconcile::verify(&g.store.db, &g.store.ledger, g.store.config()),
        Err(StoreError::Integrity)
    ));
}

/// The store-wide request reserve must equal every allocation's own charge:
/// compaction refuses a wrong total, and a store whose image lacks one has it
/// rebuilt exactly from the allocations' counters when it opens.
#[test]
fn the_request_pool_total_is_verified_and_rebuilt_on_open() {
    let f = Fixture::new(1);
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
    let set_total = |f: &Fixture, total: Option<u64>| {
        f.store
            .write(f.clock, false, |tx, _| match total {
                Some(total) => tables::raw_put(tx, schema::RATES, &[0xb9], &total.to_be_bytes()),
                None => tables::delete(tx, schema::RATES, &[0xb9]),
            })
            .unwrap()
            .into_outcome();
    };
    set_total(&f, Some(4608));
    assert!(matches!(
        reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()),
        Err(StoreError::Integrity)
    ));
    set_total(&f, None);
    let f = f.reopen();
    assert_eq!(f.store.read(crate::pools::total).unwrap(), 0);
    reconcile::verify(&f.store.db, &f.store.ledger, f.store.config()).unwrap();
}

/// Record admission counts resident request pools against the record budget,
/// so records and pools together never pass it from the record side either.
#[test]
fn record_admission_counts_request_pools_against_the_record_budget() {
    let f = Fixture::new(1);
    let budget = f.store.config().record_bytes;
    let request = publication(&f, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::RATES, &[0xb9], &budget.to_be_bytes())
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store
            .record_put(f.clock, &f.actors[0], &f.context(0, 40), &request[0]),
        Err(StoreError::Full)
    ));
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::RATES, &[0xb9], &0_u64.to_be_bytes())
        })
        .unwrap()
        .into_outcome();
    publish(&f, &request);
}
