//! SRV-01..04 under the owner's model: nothing reserved, prioritised only
//! when a budget nears full; established allocations keep receiving while
//! new, unestablished ones are refused first.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    ClockSample, MaintenanceCursor, counters,
    put::tests::{copy_request, copy_request_at},
    standing::DAY_MS,
    test_support::Fixture,
};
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
/// base the store-wide count alone decided, first come first served. MBX-01:
/// the new allocation still receives up to one normal item of its own
/// (`Budget::floor`), so strangers who filled the budget never lock it out.
#[test]
fn near_full_established_users_receive_and_new_ones_are_refused() {
    let f = small();
    others_hold(&f, 850);
    // A new allocation's first message fits its floor.
    put(&f, 81).unwrap();
    // Each copy holds one fence: it is refused once past its floor (or the
    // store-wide wall, whichever comes first), never let grow past either.
    let refused = (82..=u8::MAX).find(|id| put(&f, *id).is_err());
    assert!(
        refused.is_some_and(|id| u64::from(id - 81) <= crate::fair::Budget::Terminal.floor()),
        "past its floor a new allocation is refused first: {refused:?}"
    );
    let g = small();
    g.establish();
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
    f.establish();
    put(&f, 81).unwrap();
    let empty = crate::slots::control_charge_of_empty();
    let budget = f.store.config().control_bytes;
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.allocations += 1_000_000;
            global.control_bytes = (global.control_bytes + 1_000_000 * empty).min(budget);
            // The last maintenance pass found the one established user.
            publish_census(tx, 1)?;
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

fn days_later(f: &Fixture, days: u64) -> ClockSample {
    ClockSample {
        wall_ms: f.clock.wall_ms + days * DAY_MS,
        monotonic_ms: f.clock.monotonic_ms + days * DAY_MS,
    }
}

/// One copy through `grant` on service day `day`, written by `actor` when
/// the sender is signed in to this store.
fn deliver(f: &Fixture, day: u64, id: u8, grant: GrantId, actor: Option<&crate::Actor>) {
    let at = days_later(f, day);
    let request = copy_request_at(f, id, Wake::NONE, grant, at.wall_ms);
    f.store
        .put(at, actor, &f.context(0, 50), &request)
        .unwrap()
        .into_outcome();
}

use hub_core::mailbox::ids::GrantId;

/// Review 2026-11-30: one delivered copy used to establish an allocation at
/// once, so a mutual-grant pair (each side's one grant from the other)
/// established itself in a minute. A grant alone never counts, nor a grant a
/// device of the same allocation writes through (a self-pair); two distinct
/// grants count once both delivered for 30 service days.
#[test]
fn a_mutual_grant_pair_stays_unestablished() {
    let f = Fixture::new(1);
    let own = f.add_grant(78, 60);
    for day in 0..45 {
        let id = u8::try_from(100 + day).unwrap();
        // The pair's one grant from the other side, every day.
        deliver(&f, day, id, f.grant_id, None);
        // And a second grant written by this allocation's own device.
        deliver(&f, day, id.wrapping_add(100), own, Some(&f.actors[0]));
    }
    assert!(
        !f.store
            .is_established(f.allocation, days_later(&f, 44))
            .unwrap(),
        "a mutual pair and a self-pair never establish"
    );
    let g = Fixture::new(1);
    let second = g.add_grant(78, 60);
    for day in 0..31 {
        let id = u8::try_from(100 + day).unwrap();
        deliver(&g, day, id, g.grant_id, None);
        deliver(&g, day, id.wrapping_add(100), second, None);
        assert_eq!(
            g.store
                .is_established(g.allocation, days_later(&g, day))
                .unwrap(),
            day >= 30,
            "two grants count only after 30 days of traffic (day {day})"
        );
    }
}

/// Review 2026-11-30: past the pressure line an established Sybil fleet used
/// to grow up to the budget itself, so its members could take the whole last
/// fifth. Each established allocation now grows only up to the budget over
/// the established count, never below one normal item: a member at its share
/// is refused while an honest established user below it still receives.
#[test]
fn past_the_line_established_allocations_grow_only_to_a_fair_share() {
    let f = small();
    f.establish();
    others_hold(&f, 850);
    f.store
        .write(f.clock, false, |tx, _| publish_census(tx, 4))
        .unwrap()
        .into_outcome();
    let share = 1_000 / 4;
    put(&f, 81).unwrap();
    // The same allocation as a fleet member that already holds its share.
    f.store
        .write(f.clock, false, |tx, _| {
            let mut own = counters::allocation_usage(tx, f.allocation)?;
            let mut global = counters::global(tx)?;
            global.terminal_entries += share - own.terminal_entries;
            own.terminal_entries = share;
            counters::put_global(tx, &global)?;
            counters::put_allocation_usage(tx, f.allocation, &own)
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(put(&f, 82), Err(StoreError::Full)));
    // With room the share does not apply.
    let g = small();
    g.establish();
    g.store
        .write(g.clock, false, |tx, _| publish_census(tx, 1_000))
        .unwrap()
        .into_outcome();
    put(&g, 81).unwrap();
}

/// The census is what a full maintenance pass counted.
#[test]
fn a_full_maintenance_pass_publishes_the_established_census() {
    let f = small();
    let mut cursor = MaintenanceCursor::default();
    for _ in 0..16 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert_eq!(f.store.read(census).unwrap(), 0);
    f.establish();
    for _ in 0..16 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert_eq!(f.store.read(census).unwrap(), 1);
}
