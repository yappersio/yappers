//! Dormancy preserves sole resident copies and backfill survives a normal restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::mailbox_next::{copy::Wake, inbox::Pending};

#[test]
fn deterministic_last_slot_survives_and_returning_slot_recovers_old_and_new_bodies() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    submit(&f, &copy_request(&f, 61, Wake::NONE));
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    let anchor = *f.slots.iter().min().unwrap();
    let dormant = f.slots.iter().position(|id| *id != anchor).unwrap();
    let row = f
        .store
        .read(|tx| {
            Ok(tables::get::<SlotRecord>(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[dormant]),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(row.state, SlotState::DORMANT);
    assert_eq!(row.replay_from_seq, 1);
    let resident = meta(&f, 61).unwrap();
    assert_eq!(resident.pending_bitmap.count_ones(), 1);
    assert!(!resident.holder_evidence);
    submit(&f, &copy_request(&f, 62, Wake::NONE));
    assert_eq!(meta(&f, 62).unwrap().pending_bitmap.count_ones(), 1);
    f = f.reopen();
    let pending = f
        .store
        .pending(
            f.clock,
            &f.actors[dormant],
            &f.context(dormant, 70),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(pending.items.len(), 2);
    assert_eq!(meta(&f, 61).unwrap().pending_bitmap.count_ones(), 2);
    assert_eq!(meta(&f, 62).unwrap().pending_bitmap.count_ones(), 2);
    assert!(!meta(&f, 61).unwrap().holder_evidence);
}

#[test]
fn backfill_never_double_counts_an_already_pending_new_copy() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    submit(&f, &copy_request(&f, 63, Wake::NONE));
    let slot = f.slots[1];
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, slot);
            let mut row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            row.state = SlotState::REACTIVATING;
            row.backfill = Some(CanonicalBytes::from_value(&BackfillProgress {
                next_sequence: 1,
                captured_tail: 1,
                ext: Default::default(),
            })?);
            tables::put(tx, schema::SLOTS, &key, &row)
        })
        .unwrap()
        .into_outcome();
    let _ = f
        .store
        .pending(
            f.clock,
            &f.actors[1],
            &f.context(1, 71),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    let row =
        f.store
            .read(|tx| {
                Ok(tables::get::<SlotRecord>(
                    tx,
                    schema::SLOTS,
                    &schema::slot_key(f.allocation, slot),
                )?
                .unwrap())
            })
            .unwrap();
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
    assert_eq!(row.state, SlotState::ACTIVE);
    f = f.reopen();
    assert_eq!(meta(&f, 63).unwrap().pending_bitmap.count_ones(), 2);
}

#[test]
fn clearing_and_backfill_resume_after_restart_in_128_row_turns() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    for id in 1..=140 {
        if id == 121 {
            f.clock.wall_ms += 60_000;
            f.clock.monotonic_ms += 60_000;
        }
        submit(&f, &copy_request(&f, id, Wake::NONE));
    }
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    assert_eq!(
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome(),
        128
    );
    f = f.reopen();
    assert_eq!(
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome(),
        12
    );
    let anchor = *f.slots.iter().min().unwrap();
    let returning = f.slots.iter().position(|id| *id != anchor).unwrap();
    let first = f
        .store
        .pending(
            f.clock,
            &f.actors[returning],
            &f.context(returning, 72),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(first.items.len(), 64);
    let row = f
        .store
        .read(|tx| {
            Ok(tables::get::<SlotRecord>(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[returning]),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(
                tx,
                f.allocation,
                row.roster_slot.decode()?.slot,
                row.bitmap_position
            ))
            .unwrap(),
        128
    );
    assert_eq!(row.state, SlotState::REACTIVATING);
    f = f.reopen();
    let _ = f
        .store
        .pending(
            f.clock,
            &f.actors[returning],
            &f.context(returning, 73),
            &Pending {
                after_seq: first.next_after,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    let row = f
        .store
        .read(|tx| {
            Ok(tables::get::<SlotRecord>(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[returning]),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(
                tx,
                f.allocation,
                row.roster_slot.decode()?.slot,
                row.bitmap_position
            ))
            .unwrap(),
        140
    );
    assert_eq!(row.state, SlotState::ACTIVE);
}
