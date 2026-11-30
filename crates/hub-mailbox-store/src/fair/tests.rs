//! SRV-01..04 under the owner's model: nothing reserved, prioritised only
//! when a budget nears full; established allocations keep receiving while
//! new, unestablished ones are refused first.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{counters, put::tests::copy_request, test_support::Fixture};
use hub_core::mailbox::copy::Wake;

/// 1,000 replay fences in all, so the pressure line is at 800.
fn small() -> Fixture {
    Fixture::with_config(1, |config| {
        config.terminal_entries = 1_000;
        config.terminal_bytes = u64::MAX;
    })
}

/// Pretends other allocations hold `held` replay fences.
fn others_hold(f: &Fixture, held: u64) {
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.terminal_entries += held;
            global.terminal_bytes += held * crate::quota::TERMINAL_BYTES;
            counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
}

fn put(f: &Fixture, id: u8) -> Result<()> {
    f.store
        .put(
            f.clock,
            None,
            &f.context(0, 50),
            &copy_request(f, id, Wake::NONE),
        )
        .map(|_| ())
}

#[test]
fn the_pressure_line_is_eighty_percent() {
    assert!(!under_pressure(799, 1_000));
    assert!(under_pressure(800, 1_000));
    assert!(under_pressure(u64::MAX, u64::MAX));
}

/// Below the pressure line every allocation grows, new ones included.
#[test]
fn with_room_a_new_allocation_receives() {
    let f = small();
    others_hold(&f, 700);
    put(&f, 81).unwrap();
}

/// SRV-01: near full, a new (unestablished) allocation is refused first,
/// politely and retryably, while an established one keeps receiving. On the
/// base the store-wide count alone decided, first come first served.
#[test]
fn near_full_established_users_receive_and_new_ones_are_refused() {
    let f = small();
    others_hold(&f, 850);
    assert!(matches!(put(&f, 81), Err(StoreError::Full)));
    // A copy through a grant is real traffic: once it arrives (with room) the
    // allocation is established.
    let g = small();
    put(&g, 81).unwrap();
    others_hold(&g, 850);
    put(&g, 82).unwrap();
    // The store-wide wall itself still holds for everyone.
    others_hold(&g, 200);
    assert!(matches!(put(&g, 83), Err(StoreError::Full)));
}

/// Owner direction: a million empty Sybil allocations are bounded by their
/// own bytes, not by a count cap, and take nothing a legit user needs to
/// receive. They fill only the control budget, and past its pressure line no
/// new allocation is admitted while established ones keep receiving.
#[test]
fn a_million_empty_allocations_never_stop_a_legit_user_receiving() {
    let f = small();
    put(&f, 81).unwrap();
    let empty = crate::slots::control_charge_of_empty();
    let budget = f.store.config().control_bytes;
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.allocations += 1_000_000;
            global.control_bytes = (global.control_bytes + 1_000_000 * empty).min(budget);
            counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
    assert!(
        !f.store.new_allocation_room().unwrap(),
        "new signups refused"
    );
    put(&f, 82).unwrap();
    put(&f, 83).unwrap();
}

/// MB-3: tombstone-only and other copies reserve fences only up to the
/// allocation's own plan (`max_items` x 10), never the whole store's pool.
#[test]
fn an_allocation_holds_fences_only_up_to_its_plan() {
    let f = small();
    let cap = u64::from(hub_core::mailbox::provisioning::Plan::DEFAULT_CERTIFICATE.max_items) * 10;
    f.store
        .write(f.clock, false, |tx, _| {
            let mut own = counters::allocation_usage(tx, f.allocation)?;
            own.terminal_entries = cap;
            counters::put_allocation_usage(tx, f.allocation, &own)
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(put(&f, 81), Err(StoreError::Quota)));
}
