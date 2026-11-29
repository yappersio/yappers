//! A changing real grant set yields the single hash slot after bounded service.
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

#[test]
fn changing_129_entry_set_yields_at_the_bound_and_preserves_dirty_state() {
    let f = Fixture::new(1);
    // The fixture already owns tag77. These real batches leave exactly129 rows.
    publish(&f, 1..=64, 2).unwrap().into_outcome();
    publish(&f, 65..=128, 2).unwrap().into_outcome();
    assert!(matches!(
        publish(&f, std::iter::once(129), 2),
        Err(StoreError::RetryLater)
    ));
    let other = AllocationId::from_bytes([9; 32]);
    let mut cursor = MaintenanceCursor::default();
    cursor.hint(f.allocation);
    cursor.hint(other);
    for _ in 0..4 {
        f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    }
    assert_eq!(cursor.active, Some(f.allocation));
    assert_eq!(cursor.digest_turns, 1);
    assert!(matches!(
        f.store.maintain_grant_digest(f.clock, other),
        Err(StoreError::RetryLater)
    ));
    // An unrelated cancellation must not discard this allocation's partial job.
    f.store.abandon_grant_digest(other).unwrap();
    assert!(matches!(
        f.store.maintain_grant_digest(f.clock, other),
        Err(StoreError::RetryLater)
    ));
    // Model the preceding bounded turns without545 fsyncs. A real changed grant
    // forces the next hash turn to restart and stay pending at the quantum end.
    cursor.digest_turns = MAX_DIGEST_TURNS - 1;
    assert!(matches!(
        publish(&f, std::iter::once(1), 3),
        Err(StoreError::RetryLater)
    ));
    f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    assert_eq!(cursor.active, None);
    assert_eq!(cursor.phase, 0);
    assert_eq!(cursor.digest_turns, 0);
    assert_eq!(
        cursor.hints.iter().copied().collect::<Vec<_>>(),
        vec![other, f.allocation]
    );
    assert!(matches!(
        f.store.read(|tx| f.store.grant_digest_tx(tx, f.allocation)),
        Err(StoreError::RetryLater)
    ));
    // The other hint can acquire the global job immediately. Our real dirty set
    // still completes in two fresh turns once its generation stops changing.
    assert!(f.store.maintain_grant_digest(f.clock, other).unwrap());
    assert!(
        !f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
    assert!(
        f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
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
        if cursor.choose(&f.store).unwrap() == Some(f.allocation) {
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
fn digest_quantum_covers_the_complete_stable_protocol_bound() {
    assert_eq!(MAX_DIGEST_TURNS, 768);
    const {
        assert!(MAX_DIGEST_TURNS * crate::grants::digest::ROWS_PER_TURN >= MAX_GRANT_DECISIONS);
        assert!(
            (MAX_DIGEST_TURNS - 1) * crate::grants::digest::ROWS_PER_TURN < MAX_GRANT_DECISIONS
        );
    }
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
