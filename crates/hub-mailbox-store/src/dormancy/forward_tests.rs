//! One parked removed slot cannot starve an understood sibling's maintenance.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    mailbox_next::{
        copy::Wake,
        inbox::Pending,
        ops::FrameKind,
        requests::{Auth, AuthRole, ControlMutation},
    },
    wire::Ed25519Signature,
};

#[test]
fn opaque_removed_slot_preserves_its_bytes_without_starving_live_dormancy_or_backfill() {
    let mut f = Fixture::new(3);
    for _ in 0..3 {
        let _ = f
            .store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    submit(&f, &copy_request(&f, 64, Wake::NONE));
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .into_inner()
            .into_iter()
            .filter(|bytes| bytes.decode().unwrap().slot != f.slots[2])
            .collect(),
    )
    .unwrap();
    let roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 76);
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: f.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::SLOT_SET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store
        .slot_set(&context, &request, f.clock)
        .unwrap()
        .into_outcome();
    let removed_key = schema::slot_key(f.allocation, f.slots[2]);
    let mut opaque = f
        .store
        .read(|tx| Ok(tables::raw_get(tx, schema::REMOVED_SLOTS, &removed_key)?.unwrap()))
        .unwrap();
    opaque.extend_from_slice(&[3, 3, 1, 9]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::REMOVED_SLOTS, &removed_key, &opaque)
        })
        .unwrap()
        .into_outcome();
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    let _ = f
        .store
        .pending(
            f.clock,
            &f.actors[0],
            &f.context(0, 77),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    for _ in 0..6 {
        let _ = f
            .store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let key = schema::slot_key(f.allocation, f.slots[1]);
    let slot = f
        .store
        .read(|tx| Ok(tables::get::<SlotRecord>(tx, schema::SLOTS, &key)?.unwrap()))
        .unwrap();
    assert_eq!(slot.state, SlotState::DORMANT);
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(
                tx,
                f.allocation,
                slot.roster_slot.decode()?.slot,
                slot.bitmap_position
            ))
            .unwrap(),
        0
    );
    let context = f.context(1, 78);
    let mut auth = Auth {
        role: AuthRole::SLOT,
        allocation: f.allocation,
        slot: f.slots[1],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    auth.signature = f.slot_keys[1]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store.authenticate(&context, &auth, f.clock).unwrap();
    for _ in 0..4 {
        let _ = f
            .store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let slot = f
        .store
        .read(|tx| Ok(tables::get::<SlotRecord>(tx, schema::SLOTS, &key)?.unwrap()))
        .unwrap();
    assert_eq!(slot.state, SlotState::ACTIVE);
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(
                tx,
                f.allocation,
                slot.roster_slot.decode()?.slot,
                slot.bitmap_position
            ))
            .unwrap(),
        1
    );
    assert!(meta(&f, 64).is_some());
    assert_eq!(
        f.store
            .read(|tx| Ok(tables::raw_get(tx, schema::REMOVED_SLOTS, &removed_key)?.unwrap()))
            .unwrap(),
        opaque
    );
}

#[test]
fn opaque_backfill_parks_once_until_a_newer_format_replays_it() {
    use hub_core::codec::encode_canonical_body;
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f
            .store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    submit(&f, &copy_request(&f, 66, Wake::NONE));
    submit(&f, &copy_request(&f, 67, Wake::NONE));
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    let pending = Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    };
    let _ = f
        .store
        .pending(f.clock, &f.actors[0], &f.context(0, 80), &pending)
        .unwrap();
    for _ in 0..2 {
        let _ = f
            .store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let original = encode_canonical_body(&meta(&f, 66).unwrap()).unwrap();
    let mut opaque = original.clone();
    opaque.extend_from_slice(&[3, 3, 1, 9]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::COPY_META, &[66; 32], &opaque)
        })
        .unwrap()
        .into_outcome();
    for _ in 0..3 {
        let result = f
            .store
            .pending(f.clock, &f.actors[1], &f.context(1, 81), &pending)
            .unwrap();
        assert_eq!(result.items.len(), 1);
        let row = f
            .store
            .read(|tx| {
                Ok(tables::get::<SlotRecord>(
                    tx,
                    schema::SLOTS,
                    &schema::slot_key(f.allocation, f.slots[1]),
                )?
                .unwrap())
            })
            .unwrap();
        assert_eq!(row.state, SlotState::ACTIVE);
        assert_eq!(
            f.store
                .read(|tx| crate::slot_counts::count(
                    tx,
                    f.allocation,
                    row.roster_slot.decode()?.slot,
                    row.bitmap_position
                ))
                .unwrap(),
            1
        );
    }
    assert_eq!(
        f.store
            .read(|tx| Ok(tables::raw_get(tx, schema::COPY_META, &[66; 32])?.unwrap()))
            .unwrap(),
        opaque
    );
    assert_eq!(meta(&f, 67).unwrap().pending_bitmap.count_ones(), 2);
    f = f.reopen();
    // Make the retained test row understood, standing in for a newer reader.
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::COPY_META, &[66; 32], &original)?;
            let key = progress_key(b"backfill-retry", f.allocation, f.slots[1]);
            let mut retry: BackfillRetryRow = tables::get(tx, schema::MAINTENANCE, &key)?.unwrap();
            assert_eq!(retry.format_level, hub_core::FORMAT_LEVEL);
            retry.format_level -= 1;
            tables::put(tx, schema::MAINTENANCE, &key, &retry)
        })
        .unwrap()
        .into_outcome();
    for _ in 0..4 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let result = f
        .store
        .pending(f.clock, &f.actors[1], &f.context(1, 82), &pending)
        .unwrap();
    assert_eq!(result.items.len(), 2);
    assert_eq!(meta(&f, 66).unwrap().pending_bitmap.count_ones(), 2);
    let row = f
        .store
        .read(|tx| {
            Ok(tables::get::<SlotRecord>(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[1]),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(row.state, SlotState::ACTIVE);
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(
                tx,
                f.allocation,
                row.roster_slot.decode()?.slot,
                row.bitmap_position
            ))
            .unwrap(),
        2
    );
}
