//! The sweep over the real tables ends, however long each of them is.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::ids::DeviceId;

/// The turns one sweep takes at `now`, or `None` when it has not ended after 100.
fn sweep(maintenance: &mut Maintenance, store: &hub_store::Store, now: u64) -> Option<usize> {
    (1..=100).find(|_| {
        !maintenance
            .turn(store, AccountId::from_bytes([1; 32]), now)
            .unwrap()
            .1
    })
}

/// 0.0.5: the app held a processor core at 50-98 %. Each table's scan started over as soon as
/// it ended, so the sweep went on until all of them happened to end on one turn.
#[test]
fn a_sweep_ends_with_its_longest_table() {
    let directory = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    // Five pages and the empty identities after them, beside eleven pages.
    hub_store::mailbox::test_support::fill_lasting_rows(
        &store,
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([4; 32]),
        5 * 64,
        11 * 64,
    )
    .unwrap();
    let mut maintenance = Maintenance::default();
    let now = 1_000_000;
    assert_eq!(sweep(&mut maintenance, &store, now), Some(11));
    assert_eq!(
        sweep(&mut maintenance, &store, now + REST_MS - 1),
        Some(1),
        "a store this large rests between two sweeps"
    );
    assert!(maintenance.sweep.turns == 0, "nothing was read");
    assert_eq!(sweep(&mut maintenance, &store, now + REST_MS), Some(11));
    assert_eq!(
        sweep(&mut maintenance, &store, 1),
        Some(11),
        "a clock set back does not prolong the rest"
    );
}

#[test]
fn a_small_store_is_read_in_one_turn_without_a_rest() {
    let directory = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    let mut maintenance = Maintenance::default();
    assert_eq!(sweep(&mut maintenance, &store, 1_000), Some(1));
    assert_eq!(maintenance.ended_ms, None);
}
