//! Maintenance hints are bounded and never let one malformed namespace stop a pass.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{grants::usage_key, test_support::Fixture};
use hub_core::mailbox::storage_types::control_rows::ControlUsage;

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

#[test]
fn due_expiry_backlog_keeps_every_phase_prompt_and_releases_only_due_charges() {
    use crate::{counters, data, quota};
    use hub_core::mailbox::ids::CopyId;
    const BACKLOG: u64 = 10_000;
    let f = Fixture::new(1);
    let fence = f.clock.wall_ms - 1;
    let not_after = fence - hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    f.store
        .write(f.clock, false, |tx, _| {
            for n in 1..=BACKLOG + 1 {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&n.to_be_bytes());
                let id = CopyId::from_bytes(bytes);
                let expiry = if n == BACKLOG + 1 {
                    f.clock.wall_ms
                } else {
                    fence
                };
                tables::raw_put(
                    tx,
                    schema::TOMBSTONES,
                    &crate::data::tombstone_key(id, f.allocation),
                    &(expiry - hub_core::limits::ALLOWED_CLOCK_SKEW_MS).to_be_bytes(),
                )?;
                tables::raw_put(tx, schema::EXPIRY, &schema::expiry_key(expiry, id, 1), &[])?;
            }
            let mut total = counters::global(tx)?;
            total.terminal_entries += BACKLOG + 1;
            total.terminal_bytes += (BACKLOG + 1) * quota::TERMINAL_BYTES;
            let mut own = counters::allocation_usage(tx, f.allocation)?;
            let held = own.terminal_entries;
            own.terminal_entries += BACKLOG + 1;
            crate::fair::track(
                tx,
                crate::fair::Budget::Terminal,
                &mut total,
                held,
                own.terminal_entries,
            )?;
            counters::put_allocation_usage(tx, f.allocation, &own)?;
            counters::put_global(tx, &total)
        })
        .unwrap()
        .into_outcome();
    assert_eq!(data::fence(not_after).unwrap(), fence);
    let began = std::time::Instant::now();
    let mut cursor = MaintenanceCursor::default();
    let mut turns = 0;
    loop {
        let phase = cursor.phase;
        let turn = f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
        turns += 1;
        if phase == 0 {
            assert!(turn.processed <= data::TURN_ROWS);
        }
        let remaining = f.store.read(counters::global).unwrap().terminal_entries;
        if remaining == 1 {
            assert!(!turn.more_due_work);
            break;
        }
        assert!(
            turn.more_due_work,
            "idle backoff with {remaining} charged expiry rows, phase {phase}"
        );
        assert!(turns < 400);
    }
    let elapsed = began.elapsed();
    eprintln!(
        "LIMIT-13: {BACKLOG} expiry entries, {turns} bounded turns, {:.3}s, {:.0} entries/s",
        elapsed.as_secs_f64(),
        BACKLOG as f64 / elapsed.as_secs_f64()
    );
    assert_eq!(turns, (BACKLOG as usize).div_ceil(128) * 4 - 3);
    let total = f.store.read(counters::global).unwrap();
    assert_eq!(total.terminal_bytes, quota::TERMINAL_BYTES);
    // Equality at the replay fence is still protected, and restart/cursor loss
    // must not turn it into a due entry or keep an idle continuation alive.
    let mut restarted = MaintenanceCursor::default();
    assert_eq!(
        f.store
            .maintenance_turn(f.clock, &mut restarted)
            .unwrap()
            .processed,
        0
    );
    assert!(!restarted.has_pending());
}

#[test]
fn an_unknown_expiry_entry_advances_without_becoming_a_hot_retry() {
    let f = Fixture::new(1);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(
                tx,
                schema::EXPIRY,
                &schema::expiry_key(
                    f.clock.wall_ms - 1,
                    hub_core::mailbox::ids::CopyId::from_bytes([8; 32]),
                    255,
                ),
                &[],
            )
        })
        .unwrap()
        .into_outcome();
    let mut cursor = MaintenanceCursor::default();
    let result = f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    assert_eq!(result.processed, 0);
    assert!(!result.more_due_work);
}

#[test]
fn malformed_lookahead_does_not_roll_back_a_valid_expiry_page() {
    let f = Fixture::new(1);
    let fence = f.clock.wall_ms - 1;
    f.store
        .write(f.clock, false, |tx, _| {
            for n in 1..=128_u64 {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&n.to_be_bytes());
                let id = hub_core::mailbox::ids::CopyId::from_bytes(bytes);
                tables::raw_put(
                    tx,
                    schema::TOMBSTONES,
                    &crate::data::tombstone_key(id, f.allocation),
                    &(fence - hub_core::limits::ALLOWED_CLOCK_SKEW_MS).to_be_bytes(),
                )?;
                tables::raw_put(tx, schema::EXPIRY, &schema::expiry_key(fence, id, 1), &[])?;
            }
            tables::raw_put(tx, schema::EXPIRY, &[255], &[])?;
            let mut total = crate::counters::global(tx)?;
            total.terminal_entries += 128;
            total.terminal_bytes += 128 * crate::quota::TERMINAL_BYTES;
            let mut own = crate::counters::allocation_usage(tx, f.allocation)?;
            own.terminal_entries += 128;
            crate::counters::put_allocation_usage(tx, f.allocation, &own)?;
            crate::counters::put_global(tx, &total)
        })
        .unwrap()
        .into_outcome();
    let mut cursor = MaintenanceCursor::default();
    let result = f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    assert_eq!(result.processed, 128);
    assert!(result.more_due_work);
    assert_eq!(
        f.store
            .read(crate::counters::global)
            .unwrap()
            .terminal_entries,
        0
    );
    for _ in 0..3 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    // SRV-07: the malformed row no longer fails every expiry turn; it is
    // moved aside once and expiry carries on.
    assert_eq!(
        f.store
            .maintenance_turn(f.clock, &mut cursor)
            .unwrap()
            .quarantined,
        1
    );
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::EXPIRY, &[255]))
            .unwrap()
            .is_none()
    );
}
