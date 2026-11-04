//! One provider batch commits once and keeps exact generation/token safety.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    capacity::BackendEvent,
    put::tests::{copy_request, submit},
    test_support::Fixture,
};
use hub_core::push::PushWakeResult;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn ready_wakes(slots: u8) -> (Fixture, Vec<WakeDispatch>) {
    let mut f = Fixture::new(usize::from(slots));
    for index in 0..usize::from(slots) {
        f.store
            .push_set(
                f.clock,
                &f.actors[index],
                &f.context(index, 140),
                &PushSet {
                    decision_version: 1,
                    registration: Some(super::tests::registration(index as u8 + 1)),
                    ext: Default::default(),
                },
            )
            .unwrap()
            .into_outcome();
    }
    submit(&f, &copy_request(&f, 141, Wake::CALL));
    submit(&f, &copy_request(&f, 142, Wake::MESSAGE));
    f.clock.wall_ms += 3_000;
    f.clock.monotonic_ms += 3_000;
    let claims = f.store.take_wakes(f.clock).unwrap().into_outcome();
    assert_eq!(claims.len(), usize::from(slots) * 2);
    (f, claims)
}

#[test]
fn a_provider_batch_has_the_sync_count_of_one_immediate_completion() {
    let (f, claims) = ready_wakes(3);
    let syncs = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&syncs);
    f.store
        .message_disk
        .set_fault_hook(Some(Arc::new(move |event| {
            if event == BackendEvent::AfterSync {
                observed.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })))
        .unwrap();
    f.store
        .complete_wake(f.clock, &claims[0], PushWakeResult::SENT, 0)
        .unwrap()
        .into_outcome();
    let one = syncs.swap(0, Ordering::SeqCst);
    assert!(one > 0);
    let outcomes = claims
        .iter()
        .skip(1)
        .map(|claim| (claim, PushWakeResult::SENT))
        .collect::<Vec<_>>();
    f.store
        .complete_wakes(f.clock, &outcomes, 0)
        .unwrap()
        .into_outcome();
    assert_eq!(
        syncs.load(Ordering::SeqCst),
        one,
        "batch completion performed extra durable commits"
    );
    assert!(
        f.store
            .take_wakes(f.clock)
            .unwrap()
            .into_outcome()
            .is_empty()
    );
    assert!(crate::put::tests::meta(&f, 141).is_some());
    assert!(crate::put::tests::meta(&f, 142).is_some());
}

#[test]
fn a_future_provider_result_keeps_its_claim_and_known_siblings_finish() {
    let (mut f, claims) = ready_wakes(2);
    let outcomes = claims
        .iter()
        .enumerate()
        .map(|(index, claim)| {
            (
                claim,
                if index == 0 {
                    PushWakeResult(255)
                } else {
                    PushWakeResult::SENT
                },
            )
        })
        .collect::<Vec<_>>();
    f.store
        .complete_wakes(f.clock, &outcomes, 0)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store.complete_wakes(f.clock, &[], 0),
        Err(StoreError::Malformed)
    ));
    let repeated = std::iter::repeat_n((&claims[0], PushWakeResult::SENT), 65).collect::<Vec<_>>();
    assert!(matches!(
        f.store.complete_wakes(f.clock, &repeated, 0),
        Err(StoreError::Malformed)
    ));
    f.clock.wall_ms += crate::policy::WAKE_LEASE_MS;
    f.clock.monotonic_ms += crate::policy::WAKE_LEASE_MS;
    let mut remaining = f.store.take_wakes(f.clock).unwrap().into_outcome();
    if remaining.is_empty() {
        remaining = f.store.take_wakes(f.clock).unwrap().into_outcome();
    }
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].deadline(), claims[0].deadline());
}
