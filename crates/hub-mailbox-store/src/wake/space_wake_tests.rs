//! SPACE_WAKE is endpoint-bound, grant-limited and never widens a stored decision.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        allocation_binding::{AllocationBindingExtensions, grant_id},
        grants::{GrantState, GrantUpdate, WakeGrant},
        ids::GrantId,
        requests::GrantBatch,
    },
    push::PushWakeResult,
};

const TAG: [u8; 32] = [88; 32];
const WAKER: [u8; 32] = [200; 32];

fn install(
    f: &Fixture,
    id: GrantId,
    revision: u32,
    state: GrantState,
    wakes_per_hour: u16,
    not_after_ms: u64,
) {
    install_with_tag(f, id, revision, state, wakes_per_hour, not_after_ms, TAG);
}

fn install_with_tag(
    f: &Fixture,
    id: GrantId,
    revision: u32,
    state: GrantState,
    wakes_per_hour: u16,
    not_after_ms: u64,
    tag: [u8; 32],
) {
    install_for_slot(
        f,
        id,
        revision,
        state,
        wakes_per_hour,
        not_after_ms,
        tag,
        f.slots[0],
    );
}

#[allow(clippy::too_many_arguments)]
fn install_for_slot(
    f: &Fixture,
    id: GrantId,
    revision: u32,
    state: GrantState,
    wakes_per_hour: u16,
    not_after_ms: u64,
    tag: [u8; 32],
    slot: SlotId,
) {
    let grant = WakeGrant {
        id,
        slot,
        waker_endpoint: WAKER,
        revision,
        wakes_per_hour,
        not_after_ms,
        state,
        ext: Default::default(),
    };
    let update = GrantUpdate {
        kind: GrantKind::WAKE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new(tag),
    };
    let reply = f
        .store
        .grant_batch(
            &f.actors[0],
            &f.context(0, 70),
            &GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
    assert_eq!(
        reply.results.as_slice()[0].decode().unwrap().state,
        hub_core::mailbox::inbox::GrantResultState::APPLIED
    );
}

fn wake_id(f: &Fixture) -> GrantId {
    grant_id(f.allocation, &TAG).unwrap()
}

fn context(endpoint: [u8; 32], id: u8) -> RequestContext {
    RequestContext {
        exporter: [id; 32],
        request_id: [id; 16],
        remote_endpoint: endpoint,
    }
}

fn request(f: &Fixture, slots: &[SlotId]) -> SpaceWake {
    let id = wake_id(f);
    SpaceWake {
        entries: BoundedVec::new(slots.iter().map(|slot| (id, *slot)).collect()).unwrap(),
        ext: Default::default(),
    }
}

fn register(f: &Fixture) {
    register_slot(f, 0, 71);
}

fn register_slot(f: &Fixture, slot: usize, request: u8) {
    let _ = f
        .store
        .push_set(
            f.clock,
            &f.actors[slot],
            &f.context(slot, request),
            &PushSet {
                decision_version: 1,
                registration: Some(super::tests::registration(1)),
                ext: Default::default(),
            },
        )
        .unwrap();
}

fn take(f: &Fixture) -> Vec<WakeDispatch> {
    let first = f.store.take_wakes(f.clock).unwrap().into_outcome();
    if first.is_empty() {
        f.store.take_wakes(f.clock).unwrap().into_outcome()
    } else {
        first
    }
}

#[test]
fn a_current_grant_wakes_only_the_named_registered_slot() {
    let mut f = Fixture::new(2);
    register(&f);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let reply = f
        .store
        .space_wake(f.clock, &context(WAKER, 72), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    let wakes = take(&f);
    assert_eq!(wakes.len(), 1);
    assert_eq!(
        wakes[0].wake().class,
        hub_core::push::PushWakeClass::MESSAGE
    );
}

/// S4: a WAKE grant sealed under an old allocation roster epoch is refused;
/// the epoch must match the current roster exactly.
#[test]
fn a_grant_from_an_old_roster_epoch_is_refused() {
    let f = Fixture::new(1);
    register(&f);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let _ = f
        .store
        .write(f.clock, false, |tx, _now| {
            let key = schema::grant_key(GrantKind::WAKE, id);
            let mut row: StoredGrant = tables::get(tx, schema::GRANTS, &key)?.unwrap();
            row.epoch = row.epoch.saturating_sub(1);
            tables::put(tx, schema::GRANTS, &key, &row)
        })
        .unwrap();
    let denied = f
        .store
        .space_wake(f.clock, &context(WAKER, 73), &request(&f, &[f.slots[0]]));
    assert!(matches!(denied, Err(StoreError::Denied)));
}

#[test]
fn another_endpoint_revocation_expiry_and_no_registration_never_wake() {
    let mut f = Fixture::new(1);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let wrong = f.store.space_wake(
        f.clock,
        &context([201; 32], 73),
        &request(&f, &[f.slots[0]]),
    );
    assert!(matches!(wrong, Err(StoreError::Denied)));

    install(&f, id, 2, GrantState::REVOKED, 30, f.clock.wall_ms + 60_000);
    let revoked = f
        .store
        .space_wake(f.clock, &context(WAKER, 74), &request(&f, &[f.slots[0]]));
    assert!(matches!(revoked, Err(StoreError::Denied)));

    install(&f, id, 3, GrantState::ACTIVE, 30, f.clock.wall_ms);
    let expired = f
        .store
        .space_wake(f.clock, &context(WAKER, 75), &request(&f, &[f.slots[0]]));
    assert!(matches!(expired, Err(StoreError::Denied)));

    install(&f, id, 4, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let unregistered = f
        .store
        .space_wake(f.clock, &context(WAKER, 76), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(unregistered.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert!(take(&f).is_empty());
}

#[test]
fn a_grant_reports_rate_limited_once_its_own_hour_is_spent() {
    let mut f = Fixture::new(1);
    register(&f);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 1, f.clock.wall_ms + 60_000);
    let first = f
        .store
        .space_wake(f.clock, &context(WAKER, 77), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(first.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    let wakes = take(&f);
    assert_eq!(wakes.len(), 1);
    let _ = f
        .store
        .complete_wake(f.clock, &wakes[0], PushWakeResult::SENT, 0)
        .unwrap();
    let second = f
        .store
        .space_wake(f.clock, &context(WAKER, 78), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(second.state, PushState::RATE_LIMITED);
    assert!(take(&f).is_empty());
}

/// S12: a revoked WAKE row retires from the store when it is applied, and a
/// newer ACTIVE decision on the same id opens it again.
#[test]
fn a_revoked_wake_grant_retires_and_a_newer_active_returns() {
    let mut f = Fixture::new(1);
    register(&f);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    install(&f, id, 2, GrantState::REVOKED, 30, f.clock.wall_ms + 60_000);
    let row: Option<StoredGrant> = f
        .store
        .read(|tx| tables::get(tx, schema::GRANTS, &schema::grant_key(GrantKind::WAKE, id)))
        .unwrap();
    assert!(
        row.is_none(),
        "the acknowledged revoke left the store table"
    );
    let denied = f
        .store
        .space_wake(f.clock, &context(WAKER, 79), &request(&f, &[f.slots[0]]));
    assert!(matches!(denied, Err(StoreError::Denied)));
    install(&f, id, 3, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let reply = f
        .store
        .space_wake(f.clock, &context(WAKER, 80), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert_eq!(take(&f).len(), 1);
}

/// Item 9: a slot the frame cannot use wakes nothing, but the attempt still
/// spends its grant budget; the good entry in the same frame still wakes.
#[test]
fn a_dormant_slot_wakes_nothing_but_still_spends_its_grant_attempt() {
    let mut f = Fixture::new(2);
    register_slot(&f, 0, 71);
    register_slot(&f, 1, 72);
    let id = wake_id(&f);
    let mut slots = [f.slots[0], f.slots[1]];
    slots.sort();
    // The grant follows the member slot that stays awake; the dormant slot is
    // another device's and must not be woken by this grant anyway.
    install_for_slot(
        &f,
        id,
        1,
        GrantState::ACTIVE,
        2,
        f.clock.wall_ms + 60_000,
        TAG,
        slots[1],
    );
    let key = schema::slot_key(f.allocation, slots[0]);
    let _ = f
        .store
        .write(f.clock, false, |tx, _now| {
            let mut row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            row.state = SlotState::DORMANT;
            tables::put(tx, schema::SLOTS, &key, &row)
        })
        .unwrap();
    let reply = f
        .store
        .space_wake(f.clock, &context(WAKER, 93), &request(&f, &slots))
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert_eq!(take(&f).len(), 1, "the good slot still wakes");
    let spent = f
        .store
        .space_wake(f.clock, &context(WAKER, 96), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(
        spent.state,
        PushState::RATE_LIMITED,
        "the dormant attempt spent the grant budget"
    );
}

/// The grant's attempt budget covers the work it asks the store to do, not only successful
/// wakes: an absent slot still spends the grant's hourly token, so bad frames cannot keep the
/// writer busy for free.
#[test]
fn an_absent_slot_still_spends_the_grant_attempt_budget() {
    let mut f = Fixture::new(1);
    register(&f);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 1, f.clock.wall_ms + 60_000);
    let absent = SlotId::from_bytes([199; 16]);
    let first = f
        .store
        .space_wake(f.clock, &context(WAKER, 94), &request(&f, &[absent]))
        .unwrap()
        .into_outcome();
    assert_eq!(first.state, PushState::ACCEPTED);
    let second = f
        .store
        .space_wake(f.clock, &context(WAKER, 95), &request(&f, &[f.slots[0]]))
        .unwrap()
        .into_outcome();
    assert_eq!(second.state, PushState::RATE_LIMITED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert!(take(&f).is_empty());
}

/// M7: a grant at its own limit spends no allocation token, so another waker
/// of the same member still wakes within the hour.
#[test]
fn a_grant_at_its_own_limit_never_spends_the_allocation_budget() {
    let mut f = Fixture::new(1);
    register(&f);
    let spent = wake_id(&f);
    install(
        &f,
        spent,
        1,
        GrantState::ACTIVE,
        0,
        f.clock.wall_ms + 60_000,
    );
    for index in 0..=SPACE_WAKE_ALLOCATION_PER_HOUR {
        let reply = f
            .store
            .space_wake(f.clock, &context(WAKER, 90), &request(&f, &[f.slots[0]]))
            .unwrap()
            .into_outcome();
        assert_eq!(reply.state, PushState::RATE_LIMITED, "frame {index}");
    }
    let other_tag = [89; 32];
    let other = grant_id(f.allocation, &other_tag).unwrap();
    install_with_tag(
        &f,
        other,
        1,
        GrantState::ACTIVE,
        30,
        f.clock.wall_ms + 60_000,
        other_tag,
    );
    let reply = f
        .store
        .space_wake(
            f.clock,
            &context(WAKER, 91),
            &SpaceWake {
                entries: BoundedVec::new(vec![(other, f.slots[0])]).unwrap(),
                ext: Default::default(),
            },
        )
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert_eq!(take(&f).len(), 1);
}

/// Wake finding 1: a WAKE grant belongs to the member device that installed
/// it, so its waker can never wake another active slot of the account.
#[test]
fn a_wake_grant_never_wakes_another_member_slot() {
    let mut f = Fixture::new(2);
    register_slot(&f, 0, 71);
    register_slot(&f, 1, 72);
    let id = wake_id(&f);
    install(&f, id, 1, GrantState::ACTIVE, 30, f.clock.wall_ms + 60_000);
    let reply = f
        .store
        .space_wake(f.clock, &context(WAKER, 81), &request(&f, &[f.slots[1]]))
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert!(take(&f).is_empty(), "the phone's grant woke the laptop");
}

/// M8: one grant whose allocation is missing skips its entry and leaves the
/// rest of the frame working.
#[test]
fn an_allocation_that_is_not_ready_skips_only_its_entry() {
    let mut f = Fixture::new(1);
    register(&f);
    let good = wake_id(&f);
    install(
        &f,
        good,
        1,
        GrantState::ACTIVE,
        30,
        f.clock.wall_ms + 60_000,
    );
    let missing = GrantId::from_bytes([10; 16]);
    let grant = WakeGrant {
        id: missing,
        slot: f.slots[0],
        waker_endpoint: WAKER,
        revision: 1,
        wakes_per_hour: 30,
        not_after_ms: f.clock.wall_ms + 60_000,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    let update = GrantUpdate {
        kind: GrantKind::WAKE,
        id: missing,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new([89; 32]),
    };
    let stored = StoredGrant {
        allocation: AllocationId::from_bytes([99; 32]),
        update: CanonicalBytes::from_value(&update).unwrap(),
        epoch: 1,
        ext: Default::default(),
    };
    let _ = f
        .store
        .write(f.clock, false, |tx, _now| {
            tables::put(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WAKE, missing),
                &stored,
            )
        })
        .unwrap();
    let mut entries = vec![(good, f.slots[0]), (missing, f.slots[0])];
    entries.sort_unstable();
    let reply = f
        .store
        .space_wake(
            f.clock,
            &context(WAKER, 92),
            &SpaceWake {
                entries: BoundedVec::new(entries).unwrap(),
                ext: Default::default(),
            },
        )
        .unwrap()
        .into_outcome();
    assert_eq!(reply.state, PushState::ACCEPTED);
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    assert_eq!(take(&f).len(), 1);
}
