//! Idle reclaim tiers on service days: never-established allocations go
//! after 21 idle days; established users keep everything while there is room.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    MaintenanceCursor,
    put::tests::{copy_request, submit},
    test_support::Fixture,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::Wake,
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        requests::GrantBatch,
    },
};
use redb::ReadableDatabase;

/// Revokes the fixture's one friend grant, so no friend can write any more.
fn revoke_friend(f: &Fixture) {
    let grant = Grant {
        id: f.grant_id,
        write_key: f.writer.public_key().into_bytes(),
        revision: 2,
        max_items: 2500,
        max_bytes: 4 * 1024 * 1024,
        message_wakes_per_hour: 120,
        call_wakes_per_hour: 30,
        state: GrantState::REVOKED,
        ext: Default::default(),
    };
    let update = GrantUpdate {
        kind: GrantKind::WRITE,
        id: f.grant_id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new([77; 32]),
    };
    f.store
        .grant_batch(
            &f.actors[0],
            &f.context(0, 60),
            &GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
}

fn days_later(f: &Fixture, days: u64) -> ClockSample {
    ClockSample {
        wall_ms: f.clock.wall_ms + days * standing::DAY_MS,
        monotonic_ms: f.clock.monotonic_ms + days * standing::DAY_MS,
    }
}

/// Runs maintenance turns at `at`; the turns that found work.
fn maintain(f: &Fixture, at: ClockSample, turns: usize) {
    let mut cursor = MaintenanceCursor::default();
    for _ in 0..turns {
        f.store.maintenance_turn(at, &mut cursor).unwrap();
    }
}

fn installed(f: &Fixture) -> bool {
    f.store
        .read(|tx| Ok(tables::raw_get(tx, schema::ALLOCATIONS, f.allocation.as_bytes())?.is_some()))
        .unwrap()
}

fn grants_left(f: &Fixture) -> usize {
    f.store
        .read(|tx| {
            tables::scan_prefix(
                tx,
                schema::GRANT_ORDER,
                f.allocation.as_bytes(),
                None,
                8,
                4096,
            )
        })
        .unwrap()
        .len()
}

/// Pretends other allocations fill the control budget past the pressure line.
fn fill_control(f: &Fixture) {
    let budget = f.store.config().control_bytes;
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.control_bytes = budget / 10 * 9;
            counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
}

#[test]
fn a_never_established_allocation_is_reclaimed_after_21_idle_days() {
    let f = Fixture::new(2);
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS - 1), 16);
    assert!(installed(&f), "not idle long enough");
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 64);
    assert!(!installed(&f), "the idle allocation is reclaimed");
    assert!(!f.store.reclaim_pending().unwrap());
    let global = f.store.read(counters::global).unwrap();
    assert_eq!(global.allocations, 0);
    assert_eq!(global.control_bytes, 0);
    assert_eq!(global.record_allocations, 0);
    let ledger = f.store.ledger.begin_read().unwrap();
    assert!(
        tables::raw_get(&ledger, schema::ADMISSION_LEDGER, f.allocation.as_bytes())
            .unwrap()
            .is_none()
    );
    // Nothing of it is left that the stopped-image check would reject.
    crate::compaction::verify_live(&f.store).unwrap();
}

/// Review: a forward wall-clock step of 200 days used to make every idle
/// allocation reclaimable at once. Idle days are service days (uptime), so
/// the settled clock ages nobody.
#[test]
fn a_forward_wall_jump_reclaims_nothing() {
    let f = Fixture::new(1);
    let jump = 200 * standing::DAY_MS;
    let at = |offset: u64| ClockSample {
        wall_ms: f.clock.wall_ms + jump + offset,
        monotonic_ms: f.clock.monotonic_ms + offset,
    };
    assert!(f.store.settle_clock(at(0)).unwrap().is_none());
    let settled = at(crate::clock::CLOCK_SETTLE_MS);
    assert!(f.store.settle_clock(settled).unwrap().is_some());
    maintain(&f, settled, 64);
    assert!(installed(&f));
}

fn resident_items(f: &Fixture) -> u32 {
    f.store
        .read(|tx| counters::allocation_usage(tx, f.allocation))
        .unwrap()
        .resident_items
}

/// Owner: an established user returning after 120 days keeps everything
/// while there is room; under pressure only bulk content would go, and the
/// grants, roster and records stay.
#[test]
fn a_returning_established_user_keeps_everything() {
    let f = Fixture::new(1);
    f.establish();
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    maintain(&f, days_later(&f, 120), 64);
    assert!(installed(&f));
    assert_eq!(grants_left(&f), 1);
    let g = Fixture::new(1);
    g.establish();
    submit(&g, &copy_request(&g, 81, Wake::NONE));
    fill_control(&g);
    maintain(&g, days_later(&g, 120), 64);
    assert!(installed(&g), "never fully reclaimed");
    assert_eq!(grants_left(&g), 1, "grants stay");
}

/// Review 2026-11-30: pressure-driven deletion takes young and unestablished
/// data first. Under pressure a young allocation whose devices have been away
/// for 3 days loses its copies (it stays installed with its grants), while an
/// established user idle just as long keeps every copy.
#[test]
fn under_pressure_young_data_goes_first_and_established_data_stays() {
    let young = Fixture::new(1);
    submit(&young, &copy_request(&young, 81, Wake::NONE));
    fill_control(&young);
    maintain(&young, days_later(&young, PRESSURE_IDLE_DAYS - 1), 32);
    assert_eq!(resident_items(&young), 1, "not idle long enough");
    maintain(&young, days_later(&young, PRESSURE_IDLE_DAYS), 64);
    assert_eq!(resident_items(&young), 0, "young data goes under pressure");
    assert!(installed(&young));
    assert_eq!(grants_left(&young), 1);
    let honest = Fixture::new(1);
    honest.establish();
    submit(&honest, &copy_request(&honest, 81, Wake::NONE));
    fill_control(&honest);
    maintain(&honest, days_later(&honest, PRESSURE_IDLE_DAYS + 10), 64);
    assert_eq!(
        resident_items(&honest),
        1,
        "established data is never pressure-deleted"
    );
    // Without pressure the young allocation keeps its copies too.
    let calm = Fixture::new(1);
    submit(&calm, &copy_request(&calm, 81, Wake::NONE));
    maintain(&calm, days_later(&calm, PRESSURE_IDLE_DAYS + 1), 64);
    assert_eq!(resident_items(&calm), 1);
}

#[test]
fn reclaims_per_day_are_rate_limited() {
    let f = Fixture::new(1);
    let later = days_later(&f, UNESTABLISHED_IDLE_DAYS + 1);
    let today = f.store.service_day(later);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(
                tx,
                schema::META,
                STARTED,
                &[today.to_be_bytes(), DAILY_RECLAIMS.to_be_bytes()].concat(),
            )
        })
        .unwrap()
        .into_outcome();
    assert!(!f.store.consider_reclaim(later, f.allocation).unwrap());
    let tomorrow = days_later(&f, UNESTABLISHED_IDLE_DAYS + 2);
    assert!(f.store.consider_reclaim(tomorrow, f.allocation).unwrap());
}

#[test]
fn a_private_mailbox_never_reclaims() {
    struct Entropy;
    impl hub_crypto::EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> std::result::Result<(), hub_crypto::EntropyError> {
            bytes.fill(5);
            Ok(())
        }
    }
    let account = hub_crypto::AccountMnemonic::generate(&mut Entropy)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let private = Fixture::private(1, &account);
    revoke_friend(&private);
    maintain(&private, days_later(&private, 400), 32);
    assert!(installed(&private));
}

fn sign_in(f: &Fixture, at: ClockSample) {
    f.store
        .pending(
            at,
            &f.actors[0],
            &f.context(0, 70),
            &hub_core::mailbox::inbox::Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
}

/// Publishes revision `revision` of the recovery record at `at`.
fn write_record(f: &Fixture, at: ClockSample, revision: u8) {
    let previous = (revision > 1).then_some([revision - 1; 32]);
    for request in crate::records::fixtures::publication(
        f,
        hub_core::mailbox::records::RecordKind::RECOVERY,
        revision,
        u64::from(revision),
        previous,
        &[vec![1; 49]],
    ) {
        f.store
            .record_put(at, &f.actors[0], &f.context(0, 40), &request)
            .unwrap()
            .into_outcome();
    }
}

/// Review 2026-11-30 (round 5): a quiet new user with one device who opens
/// the app daily but whom nobody messages was fully reclaimed after 21 days
/// even on an empty store. With room a sign-in keeps them seen.
#[test]
fn a_sign_in_only_user_on_a_store_with_room_is_never_reclaimed() {
    let f = Fixture::new(1);
    write_record(&f, f.clock, 1);
    for day in 1..=60 {
        sign_in(&f, days_later(&f, day));
        if day % 10 == 0 {
            maintain(&f, days_later(&f, day), 16);
        }
    }
    assert!(installed(&f), "a quiet user on a store with room stays");
    assert!(
        !f.store
            .is_established(f.allocation, days_later(&f, 60))
            .unwrap(),
        "signing in never counts toward standing"
    );
}

/// Review 2026-11-30: under pressure a bare sign-in does not count as being
/// seen, so an unestablished fleet that signs in every 20 days is fully
/// reclaimed after the idle window and its records and grants go.
#[test]
fn a_fleet_that_only_signs_in_is_reclaimed_under_pressure() {
    let f = Fixture::new(1);
    write_record(&f, f.clock, 1);
    assert!(f.store.read(counters::global).unwrap().record_bytes > 0);
    fill_control(&f);
    sign_in(&f, days_later(&f, 20));
    maintain(&f, days_later(&f, 20), 16);
    assert!(installed(&f), "not idle long enough");
    sign_in(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1));
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 64);
    assert!(!installed(&f), "under pressure signing in is not use");
    assert_eq!(grants_left(&f), 0);
    assert_eq!(f.store.read(counters::global).unwrap().record_bytes, 0);
}

/// The full tier never takes an established user, under pressure or not.
#[test]
fn an_established_user_is_never_fully_reclaimed() {
    let f = Fixture::new(1);
    f.establish();
    fill_control(&f);
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 5), 64);
    assert!(installed(&f));
    assert_eq!(grants_left(&f), 1);
}

/// A real user who writes on distinct days becomes established through the
/// age route and stays; signing in every day never does.
#[test]
fn a_real_user_who_writes_on_distinct_days_stays() {
    let f = Fixture::new(1);
    for (revision, day) in [(1, 0), (2, 10), (3, 20), (4, 31)] {
        write_record(&f, days_later(&f, day), revision);
    }
    assert!(
        f.store
            .is_established(f.allocation, days_later(&f, 31))
            .unwrap()
    );
    maintain(&f, days_later(&f, 60), 64);
    assert!(installed(&f));
    let idle = Fixture::new(1);
    for day in 0..40 {
        sign_in(&idle, days_later(&idle, day));
    }
    assert!(
        !idle
            .store
            .is_established(idle.allocation, days_later(&idle, 39))
            .unwrap(),
        "a sign-in-only allocation never ages into standing"
    );
}
