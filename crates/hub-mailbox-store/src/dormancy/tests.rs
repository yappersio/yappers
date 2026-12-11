//! Dormancy preserves sole resident copies and backfill survives a normal restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::mailbox::{copy::Wake, inbox::Pending};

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

/// F5: an active sibling declines a copy (`NOT_ADDRESSED`), then the addressed slot turns
/// dormant. The clearing turn finds that slot's bit the last one, but no device stored the
/// body: it stays for backfill, and the returning slot reads it.
#[test]
fn a_slot_turning_dormant_after_a_sibling_declined_keeps_the_only_copy() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    submit(&f, &copy_request(&f, 64, Wake::NONE));
    let anchor_id = *f.slots.iter().min().unwrap();
    let anchor = f.slots.iter().position(|id| *id == anchor_id).unwrap();
    let dormant = 1 - anchor;
    crate::put::tests::ack(
        &f,
        anchor,
        64,
        hub_core::mailbox::inbox::AckDisposition::NOT_ADDRESSED,
    );
    assert_eq!(meta(&f, 64).unwrap().pending_bitmap.count_ones(), 1);
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    for _ in 0..3 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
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
    let kept = meta(&f, 64);
    assert!(kept.is_some(), "the sole un-held copy stays");
    let kept = kept.unwrap();
    assert_eq!(kept.pending_bitmap, 0);
    assert!(kept.retained_for_backfill && !kept.holder_evidence);
    let pending = f
        .store
        .pending(
            f.clock,
            &f.actors[dormant],
            &f.context(dormant, 72),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(pending.items.len(), 1, "the returning slot backfills it");
    assert_eq!(meta(&f, 64).unwrap().pending_bitmap.count_ones(), 1);
}

/// A3: no early release drops a body no device stored. Displacement and eviction refuse it,
/// and the last pending bit going (an ACK that is not `STORED`, or a dormant slot's clearing)
/// keeps it while a slot can replay it; with a `STORED` ACK behind it, it goes.
#[test]
fn no_early_release_drops_an_unstored_body() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 65, Wake::NONE));
    // A second copy, STORED by one of its two slots.
    submit(&f, &copy_request(&f, 66, Wake::NONE));
    crate::put::tests::ack(&f, 0, 66, hub_core::mailbox::inbox::AckDisposition::STORED);
    let slot = f.slots[1];
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, slot);
            let mut row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            row.state = SlotState::DORMANT;
            tables::put(tx, schema::SLOTS, &key, &row)
        })
        .unwrap()
        .into_outcome();
    let id = hub_core::mailbox::ids::CopyId::from_bytes([65; 32]);
    f.store
        .write(f.clock, false, |tx, _| {
            let mut row = data::metadata(tx, id)?.unwrap();
            assert!(!data::release_copy_tx(
                tx,
                &mut row,
                data::Release::Displace
            )?);
            assert!(!data::release_copy_tx(
                tx,
                &mut row,
                data::Release::Evict { today: 0 }
            )?);
            // Clear the first bit as an ACK would, then let the last one go un-stored.
            let first = row.pending_bitmap & row.pending_bitmap.wrapping_neg();
            data::update_slot_counts(tx, row.allocation, first, row.sequence, false)?;
            row.pending_bitmap &= !first;
            tables::put(tx, schema::COPY_META, id.as_bytes(), &row)?;
            let last = row.pending_bitmap;
            assert!(!data::release_copy_tx(
                tx,
                &mut row,
                data::Release::LastBit {
                    bit: last,
                    stored: false
                }
            )?);
            Ok(())
        })
        .unwrap()
        .into_outcome();
    let row = meta(&f, 65);
    assert!(row.is_some(), "the un-stored body stays");
    let row = row.unwrap();
    assert!(row.retained_for_backfill && row.pending_bitmap == 0);
    f.store
        .read(|tx| {
            assert!(tables::raw_get(tx, schema::COPY_BODIES, &[65; 32])?.is_some());
            Ok(())
        })
        .unwrap();

    // With a STORED ACK behind it, displacement may take it.
    f.store
        .write(f.clock, false, |tx, _| {
            let mut row =
                data::metadata(tx, hub_core::mailbox::ids::CopyId::from_bytes([66; 32]))?.unwrap();
            assert!(row.holder_evidence);
            assert!(data::release_copy_tx(
                tx,
                &mut row,
                data::Release::Displace
            )?);
            Ok(())
        })
        .unwrap()
        .into_outcome();
    assert!(meta(&f, 66).is_none());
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

/// Review 2026-11-30 (MB-15 follow-up): quota eviction waits for every
/// sibling with a pending bit, so a device that never comes back must not
/// pin a copy another device already stored. Once the sibling is unseen for
/// 15 days it turns dormant, its clearing turn drops its bit, and the stored
/// copy is released.
#[test]
fn a_dormant_sibling_no_longer_pins_a_stored_copy() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    submit(&f, &copy_request(&f, 67, Wake::NONE));
    let anchor_id = *f.slots.iter().min().unwrap();
    let anchor = f.slots.iter().position(|id| *id == anchor_id).unwrap();
    crate::put::tests::ack(
        &f,
        anchor,
        67,
        hub_core::mailbox::inbox::AckDisposition::STORED,
    );
    let held = meta(&f, 67).unwrap();
    assert!(held.holder_evidence);
    assert_eq!(held.pending_bitmap.count_ones(), 1, "the sibling's bit");
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    for _ in 0..4 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    assert!(
        meta(&f, 67).is_none(),
        "the dormant sibling's bit is cleared and the stored copy released"
    );
}
