//! SRV-01..04: one allocation or a Sybil group exhausts only its own share.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{put::tests::copy_request, test_support::Fixture};
use hub_core::mailbox::copy::Wake;

/// Fences count one per entry; the byte budgets count in KiB here.
const fn unit(budget: Budget) -> u64 {
    match budget {
        Budget::Terminal => 1,
        _ => 1024,
    }
}

/// A store whose every budget gives ten allocations a 50-unit floor and a
/// 500-unit pool, so the arithmetic below is easy to follow.
fn small() -> Fixture {
    Fixture::with_config(1, |config| {
        config.allocation_capacity = 10;
        config.control_bytes = 1_000 * 1024;
        config.record_bytes = 1_000 * 1024 + config.request_pool_bytes;
        config.terminal_entries = 1_000;
        config.terminal_bytes = u64::MAX;
        config.resident_body_bytes = 1_000 * 1024;
    })
}

/// `admit` with every amount in `budget`'s units.
fn admit_in(
    f: &Fixture,
    budget: Budget,
    global: &mut GlobalUsage,
    used: u64,
    old: u64,
    new: u64,
) -> Result<()> {
    let u = unit(budget);
    f.store
        .read(|tx| admit(tx, budget, global, used * u, old * u, new * u))
}

#[test]
fn shares_split_every_budget_into_floors_and_a_pool() {
    let f = small();
    for budget in Budget::ALL {
        let share = f.store.read(|tx| share(tx, budget)).unwrap();
        let u = unit(budget);
        assert_eq!(
            share,
            Share {
                total: 1_000 * u,
                floor: 50 * u,
                pool: 500 * u
            },
            "{budget:?}"
        );
    }
}

/// Before, every budget was one store-wide wall: Sybil allocations that
/// filled it refused every other allocation's growth (SRV-01..04). Now an
/// attacker that holds the whole pool still leaves every floor intact.
#[test]
fn a_pool_held_by_attackers_never_takes_an_honest_floor() {
    let f = small();
    for budget in Budget::ALL {
        let mut global = GlobalUsage::empty();
        // One attacker takes its floor and then the whole pool.
        admit_in(&f, budget, &mut global, 550, 0, 550).unwrap();
        // A second one gets its floor, but nothing of the spent pool.
        admit_in(&f, budget, &mut global, 600, 0, 50).unwrap();
        assert!(
            matches!(
                admit_in(&f, budget, &mut global, 601, 50, 51),
                Err(StoreError::Full)
            ),
            "{budget:?}"
        );
        // Eight honest allocations still fill their floors exactly.
        let mut used = 600;
        for _ in 0..8 {
            used += 50;
            admit_in(&f, budget, &mut global, used, 0, 50).unwrap();
        }
        assert_eq!(used, 1_000);
    }
}

/// Under pressure (half the pool held) no allocation may grow past
/// `pool / holders`, so a group of Sybils gets one share each, not the rest.
#[test]
fn under_pressure_each_holder_is_held_to_its_fair_share() {
    let f = small();
    for budget in Budget::ALL {
        let mut global = GlobalUsage::empty();
        // Two holders with 150 of pool each: 300 > 250, so pressure is on.
        admit_in(&f, budget, &mut global, 200, 0, 200).unwrap();
        admit_in(&f, budget, &mut global, 400, 0, 200).unwrap();
        // Either may grow to its fair share: 500 / 2 = 250 of pool.
        admit_in(&f, budget, &mut global, 500, 200, 300).unwrap();
        let refused = admit_in(&f, budget, &mut global, 501, 300, 301);
        assert!(
            matches!(refused, Err(StoreError::Full | StoreError::RetryLater)),
            "{budget:?}: {refused:?}"
        );
        // Shrinking is always admitted, and frees the counts exactly.
        admit_in(&f, budget, &mut global, 300, 300, 0).unwrap();
        admit_in(&f, budget, &mut global, 0, 200, 0).unwrap();
        assert!(global == GlobalUsage::empty());
    }
}

/// SRV-01 on the real PUT path: an allocation whose pool share is spent is
/// refused before the store-wide fence count is reached, so the fences the
/// other allocations' floors need stay free. On the base the store-wide
/// count alone decided, and this PUT was accepted.
#[test]
fn a_put_past_its_own_fence_share_is_refused_before_the_store_wall() {
    let f = small();
    let allocation = f.allocation;
    f.store
        .write(f.clock, false, |tx, _| {
            let mut usage = counters::allocation_usage(tx, allocation)?;
            let mut global = counters::global(tx)?;
            // This allocation holds 300 fences (250 of pool); others hold
            // the other 250 of pool.
            let held = 300 - usage.terminal_entries;
            usage.terminal_entries = 300;
            global.terminal_entries += held;
            global.terminal_bytes += held * crate::quota::TERMINAL_BYTES;
            global.terminal_excess = 500;
            global.terminal_holders = 2;
            counters::put_allocation_usage(tx, allocation, &usage)?;
            counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
    let request = copy_request(&f, 91, Wake::NONE);
    let used = f
        .store
        .read(|tx| Ok(counters::global(tx)?.terminal_entries))
        .unwrap();
    assert!(used < 1_000, "the store-wide wall is not reached");
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &request),
        Err(StoreError::Full)
    ));
}
