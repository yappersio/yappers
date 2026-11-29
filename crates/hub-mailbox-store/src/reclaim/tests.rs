//! Idle reclaim: an allocation with no friends and no sign-in for 90 days
//! leaves nothing behind but its replay fences; anything else is kept.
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
        wall_ms: f.clock.wall_ms + days * DAY_MS,
        monotonic_ms: f.clock.monotonic_ms + days * DAY_MS,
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

#[test]
fn an_idle_allocation_without_friends_is_reclaimed_completely() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    revoke_friend(&f);
    // Not yet: its devices were seen within 90 days.
    maintain(&f, days_later(&f, 89), 16);
    assert!(installed(&f));
    let later = days_later(&f, u64::from(IDLE_RECLAIM_DAYS) + 1);
    maintain(&f, later, 64);
    assert!(!installed(&f), "the idle allocation is reclaimed");
    assert!(!f.store.reclaim_pending().unwrap());
    let global = f.store.read(counters::global).unwrap();
    assert_eq!(global.allocations, 0);
    assert_eq!(global.control_bytes, 0);
    assert_eq!(global.resident_body_bytes, 0);
    assert_eq!(
        (
            global.control_excess,
            global.terminal_excess,
            global.body_excess
        ),
        (0, 0, 0)
    );
    let ledger = f.store.ledger.begin_read().unwrap();
    assert!(
        tables::raw_get(&ledger, schema::ADMISSION_LEDGER, f.allocation.as_bytes())
            .unwrap()
            .is_none()
    );
    // Nothing of it is left that the stopped-image check would reject.
    crate::compaction::verify_live(&f.store).unwrap();
}

#[test]
fn an_allocation_with_a_friend_or_on_a_private_mailbox_is_kept() {
    let f = Fixture::new(1);
    maintain(&f, days_later(&f, 400), 32);
    assert!(installed(&f), "an active grant keeps it");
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
    assert!(installed(&private), "a private mailbox never reclaims");
}
