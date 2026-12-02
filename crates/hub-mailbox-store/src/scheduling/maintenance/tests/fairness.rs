//! A changing real grant set delays only its own digest (SRV-10).
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        allocation_binding::{AllocationBindingExtensions, grant_id},
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        requests::GrantBatch,
    },
};

fn update(f: &Fixture, tag: u8, revision: u32) -> CanonicalBytes<GrantUpdate, 219> {
    let id = grant_id(f.allocation, &[tag; 32]).unwrap();
    let body = Grant {
        id,
        write_key: f.writer.public_key().into_bytes(),
        revision,
        max_items: 100,
        max_bytes: 65536,
        message_wakes_per_hour: 2,
        call_wakes_per_hour: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&body).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new([tag; 32]),
    })
    .unwrap()
}

fn publish(
    f: &Fixture,
    tags: impl Iterator<Item = u8>,
    revision: u32,
) -> Result<crate::StoreCommit<hub_core::mailbox::replies::GrantBatchReply>> {
    let mut updates = tags.map(|tag| update(f, tag, revision)).collect::<Vec<_>>();
    updates.sort_by_key(|bytes| bytes.decode().unwrap().id);
    f.store.grant_batch(
        f.actors.first().unwrap(),
        &f.context(0, 70),
        &GrantBatch {
            grants: BoundedVec::new(updates).unwrap(),
            ext: Default::default(),
        },
        f.clock,
    )
}

/// SRV-10: a dirty grant set no longer owns one store-wide digest job. Before,
/// `maintain_grant_digest(other)` returned `RetryLater` for every other
/// allocation until this one finished (up to 768 turns), and the scheduler
/// stayed pinned in the digest phase. Now each allocation has its own job,
/// advanced one step per turn, and the other phases keep running.
#[test]
fn a_dirty_grant_set_never_holds_the_digest_work_of_others() {
    let f = Fixture::new(1);
    // The fixture already owns tag77. These real batches leave exactly 129 rows.
    publish(&f, 1..=64, 2).unwrap().into_outcome();
    publish(&f, 65..=128, 2).unwrap().into_outcome();
    assert!(matches!(
        publish(&f, std::iter::once(129), 2),
        Err(StoreError::RetryLater)
    ));
    let other = AllocationId::from_bytes([9; 32]);
    let mut cursor = MaintenanceCursor::default();
    cursor.hint(f.allocation);
    for _ in 0..4 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert_eq!(cursor.phase, 0, "the digest phase is never pinned");
    assert!(cursor.has_pending(), "the unfinished job keeps work due");
    assert!(
        f.store.maintain_grant_digest(f.clock, other).unwrap(),
        "another allocation is served while this job is unfinished"
    );
    // A real change restarts only this allocation's own job.
    assert!(matches!(
        publish(&f, std::iter::once(1), 3),
        Err(StoreError::RetryLater)
    ));
    for _ in 0..12 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert!(
        f.store
            .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
            .is_ok()
    );
    assert!(!f.store.grant_digests_pending().unwrap());
}

#[test]
fn a_refilled_hint_queue_still_reaches_the_allocation_scan() {
    let f = Fixture::new(1);
    let hinted = AllocationId::from_bytes([1; 32]);
    let mut cursor = MaintenanceCursor::default();
    let mut scanned = 0;
    for _ in 0..20 {
        // Phase 3 requeues a productive allocation, so the queue never empties.
        assert!(cursor.hint(hinted));
        if cursor.choose(&f.store, f.clock).unwrap() == Some(f.allocation) {
            scanned += 1;
        }
        assert!(cursor.hint_streak <= MAX_CONSECUTIVE_HINTS);
    }
    assert!(
        scanned > 0,
        "one refilled hint starved the round-robin scan of every other allocation"
    );
}

#[test]
fn active_allocation_reserves_room_to_requeue_behind_a_full_hint_set() {
    let active = AllocationId::from_bytes([1; 32]);
    let mut cursor = MaintenanceCursor {
        active: Some(active),
        ..Default::default()
    };
    for marker in 2..=32 {
        assert!(cursor.hint(AllocationId::from_bytes([marker; 32])));
    }
    assert!(!cursor.hint(AllocationId::from_bytes([33; 32])));
    assert!(cursor.hint(active));
    cursor.active = None;
    assert!(cursor.hint(active));
    assert_eq!(cursor.hints.len(), MAX_HINTS);
    assert_eq!(cursor.hints.back(), Some(&active));
}
