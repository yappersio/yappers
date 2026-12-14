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

/// Pretends other allocations fill the inbox body budget past the pressure line.
fn fill_bodies(f: &Fixture) {
    let budget = crate::fair::Budget::Bodies.total(f.store.config());
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.resident_body_bytes = budget / 10 * 9;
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
/// established user idle just as long keeps every copy. Only inbox body
/// pressure deletes copies (MBX-01).
///
/// 0.0.3 review (mailbox fix-first 1): only copies a device already holds go;
/// see `pressure_never_deletes_an_unread_copy` for the only-copy case.
#[test]
fn under_pressure_young_data_goes_first_and_established_data_stays() {
    use crate::{AckDisposition, put::tests::ack};
    let young = Fixture::new(2);
    submit(&young, &copy_request(&young, 81, Wake::NONE));
    // One device stored it; its sibling has not fetched it yet.
    ack(&young, 0, 81, AckDisposition::STORED);
    fill_bodies(&young);
    maintain(&young, days_later(&young, PRESSURE_IDLE_DAYS - 1), 32);
    assert_eq!(resident_items(&young), 1, "not idle long enough");
    maintain(&young, days_later(&young, PRESSURE_IDLE_DAYS), 64);
    assert_eq!(
        resident_items(&young),
        0,
        "young held data goes under pressure"
    );
    assert!(installed(&young));
    assert_eq!(grants_left(&young), 1);
    let honest = Fixture::new(1);
    honest.establish();
    submit(&honest, &copy_request(&honest, 81, Wake::NONE));
    fill_bodies(&honest);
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

/// 0.0.3 review (mailbox fix-first 1): a quiet new user on a store whose
/// bodies are past the pressure line lost an unexpired DM nobody had fetched
/// after 3 idle days: bulk reclaim deleted copies without holder evidence. An
/// unheld copy is the only copy; it stays until it is read or expires.
#[test]
fn pressure_never_deletes_an_unread_copy() {
    let f = Fixture::new(1);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    fill_bodies(&f);
    maintain(&f, days_later(&f, PRESSURE_IDLE_DAYS + 5), 64);
    assert_eq!(resident_items(&f), 1, "the only copy of a DM stays");
    assert!(
        !f.store.reclaim_pending().unwrap(),
        "no job is left spinning"
    );
}

/// 0.0.3 review (mailbox fix-first 1): a never-established allocation lost
/// its whole allocation, waiting mail included, after 21 unseen days on a
/// store with room. Unread mail keeps it until the mail is read or expires.
#[test]
fn an_idle_new_user_with_unread_mail_is_not_reclaimed() {
    let f = Fixture::new(1);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 64);
    assert!(installed(&f), "unread mail keeps the allocation");
    assert_eq!(resident_items(&f), 1);
    assert_eq!(grants_left(&f), 1);
}

/// 0.0.3 review (mailbox fix-first 1): recovery state is never erased for
/// idleness, under pressure or not; only an allocation holding nothing a user
/// could need back is reclaimed.
#[test]
fn an_idle_new_user_keeps_its_recovery_record() {
    let f = Fixture::new(1);
    write_record(&f, f.clock, 1);
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 64);
    assert!(installed(&f), "a recovery record keeps the allocation");
    assert!(f.store.read(counters::global).unwrap().record_bytes > 0);
}

/// A copy that arrives after the full reclaim was chosen stops it before the
/// admission goes.
#[test]
fn mail_arriving_after_a_full_reclaim_starts_stops_it() {
    let f = Fixture::new(1);
    let later = days_later(&f, UNESTABLISHED_IDLE_DAYS + 1);
    assert!(f.store.consider_reclaim(later, f.allocation).unwrap());
    f.store
        .put(
            later,
            None,
            &f.context(0, 50),
            &copy_request(&f, 81, Wake::NONE),
        )
        .unwrap()
        .into_outcome();
    maintain(&f, later, 64);
    assert!(installed(&f));
    assert_eq!(resident_items(&f), 1);
    assert!(!f.store.reclaim_pending().unwrap());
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
/// seen, so an unestablished fleet that signs in every 20 days and holds
/// nothing a user could need back is fully reclaimed after the idle window
/// and its grants go. (0.0.3: one holding a record keeps it, see
/// `an_idle_new_user_keeps_its_recovery_record`; its growth is bounded by
/// fair shares and the enrollment stop instead.)
#[test]
fn a_fleet_that_only_signs_in_is_reclaimed_under_pressure() {
    let f = Fixture::new(1);
    fill_control(&f);
    sign_in(&f, days_later(&f, 20));
    maintain(&f, days_later(&f, 20), 16);
    assert!(installed(&f), "not idle long enough");
    sign_in(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1));
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 64);
    assert!(!installed(&f), "under pressure signing in is not use");
    assert_eq!(grants_left(&f), 0);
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

/// MBX-16: a user is reclaimed after three idle weeks, comes back with the same certificate,
/// and the replay fence of a copy from before then expires. Expiry must keep running.
#[test]
fn an_old_fence_of_a_returning_user_does_not_stop_expiry() {
    use crate::{AckDisposition, put::tests::ack};
    use hub_core::{
        mailbox::{ops::FrameKind, requests::ControlMutation},
        wire::Ed25519Signature,
    };
    let f = Fixture::new(1);
    submit(&f, &copy_request(&f, 81, Wake::NONE)); // not_after: 29 days from now
    // Read and stored: its replay fence outlives the body.
    ack(&f, 0, 81, AckDisposition::STORED);
    let gone = days_later(&f, UNESTABLISHED_IDLE_DAYS + 1);
    maintain(&f, gone, 256);
    assert!(
        !installed(&f),
        "reclaimed; its copy's replay fence stays until it expires"
    );

    // The same seed enrolls again (orphans.rs `readmit_locked`).
    let context = f.context(0, 90);
    let mut install = ControlMutation {
        roster: CanonicalBytes::from_value(&f.roster).unwrap(),
        actor_slot: f.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    install.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &install.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store
        .allocate(&context, &install, gone)
        .unwrap()
        .into_outcome();
    assert!(installed(&f));

    // The old fence comes due.
    let later = days_later(&f, 31);
    for _ in 0..64 {
        let swept = f.store.sweep_expired(later);
        assert!(
            swept.is_ok(),
            "expiry must keep running for every other allocation: {:?}",
            swept.err().map(|error| error.code())
        );
    }
    assert_eq!(f.store.read(counters::global).unwrap().terminal_entries, 0);
}

/// MBX-14: fifty friends are added, deliver once and are removed. Their rate and usage rows
/// must go with them, and a full reclaim of the allocation leaves nothing behind.
#[test]
fn rows_of_revoked_grants_are_deleted() {
    use crate::{
        AckDisposition,
        put::tests::{ack, copy_request_via},
    };
    let f = Fixture::new(1);
    let orphan_rows = |f: &Fixture| {
        f.store
            .read(|tx| {
                Ok(
                    tables::scan_prefix(tx, schema::RATES, &[0, 1], None, 4096, 1 << 20)?.len()
                        + tables::scan_prefix(tx, schema::USAGE, &[1], None, 4096, 1 << 20)?.len(),
                )
            })
            .unwrap()
    };
    let before = orphan_rows(&f);
    for (round, tag) in (100..150_u8).enumerate() {
        // Each grant batch has its own request id (a reused one is an exact retry), and
        // revisions only rise (a revoke raises the allocation's grant floor).
        let revision = u32::try_from(round).unwrap() * 2 + 1;
        let grant = f.set_grant(tag, tag, revision, GrantState::ACTIVE);
        submit(&f, &copy_request_via(&f, tag, Wake::NONE, grant));
        ack(&f, 0, tag, AckDisposition::STORED);
        f.set_grant(tag, tag + 60, revision + 1, GrantState::REVOKED);
    }
    let after = orphan_rows(&f);
    assert_eq!(
        after,
        before,
        "{} rows are left for 50 removed friends",
        after - before
    );
    revoke_friend(&f);
    maintain(&f, days_later(&f, UNESTABLISHED_IDLE_DAYS + 1), 256);
    assert!(!installed(&f));
    assert_eq!(
        orphan_rows(&f),
        0,
        "nothing of a reclaimed allocation may be left"
    );
}

/// Pretends ~205 fresh Sybil allocations hold 56 MiB of records each.
fn fill_records(f: &Fixture) {
    let budget = crate::fair::Budget::Records.total(f.store.config());
    f.store
        .write(f.clock, false, |tx, _| {
            let mut global = counters::global(tx)?;
            global.record_bytes = budget / 10 * 9;
            counters::put_global(tx, &global)
        })
        .unwrap()
        .into_outcome();
}

/// MBX-01: strangers who fill the record budget must neither refuse an honest new user's
/// first record nor delete its waiting mail (record pressure is not body pressure).
#[test]
fn strangers_record_pressure_keeps_a_new_users_first_record_and_waiting_mail() {
    let honest = Fixture::new(1);
    submit(&honest, &copy_request(&honest, 81, Wake::NONE));
    fill_records(&honest);
    let first = crate::records::fixtures::publication(
        &honest,
        hub_core::mailbox::records::RecordKind::RECOVERY,
        1,
        1,
        None,
        &[vec![1; 49]],
    )
    .into_iter()
    .next()
    .unwrap();
    let published = honest
        .store
        .record_put(
            honest.clock,
            &honest.actors[0],
            &honest.context(0, 40),
            &first,
        )
        .map(|commit| commit.into_outcome());
    maintain(&honest, days_later(&honest, PRESSURE_IDLE_DAYS), 64);
    let kept = resident_items(&honest);
    assert!(
        published.is_ok() && kept == 1,
        "first record refused: {:?}; waiting copies left: {kept} of 1",
        published.err().map(|error| error.code())
    );
}
