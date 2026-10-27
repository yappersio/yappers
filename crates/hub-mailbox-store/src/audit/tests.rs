//! Exact recounts survive restart and concurrent mutations without deleting ciphertext.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{ack, copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::mailbox_next::{copy::Wake, inbox::AckDisposition};

#[test]
fn recount_includes_scanned_unscanned_and_post_capture_mutations() {
    let mut f = Fixture::new(2);
    for id in 1..=140 {
        if id == 121 {
            f.clock.wall_ms += 60_000;
            f.clock.monotonic_ms += 60_000;
        }
        submit(&f, &copy_request(&f, id, Wake::NONE));
    }
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, f.slots[0]);
            let row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            crate::slot_counts::repair(tx, f.allocation, f.slots[0], row.bitmap_position, 0)
        })
        .unwrap()
        .into_outcome();
    assert!(
        f.store
            .audit_slot_counts(f.clock, f.allocation, f.slots[0])
            .unwrap()
            .into_outcome()
            .is_none()
    );
    ack(&f, 0, 1, AckDisposition::STORED);
    ack(&f, 0, 140, AckDisposition::NOT_ADDRESSED);
    submit(&f, &copy_request(&f, 200, Wake::NONE));
    f = f.reopen();
    assert_eq!(
        f.store
            .audit_slot_counts(f.clock, f.allocation, f.slots[0])
            .unwrap()
            .into_outcome(),
        Some(139)
    );
    let row = f
        .store
        .read(|tx| {
            Ok(tables::get::<SlotRecord>(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[0]),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(
        f.store
            .read(|tx| crate::slot_counts::count(tx, f.allocation, f.slots[0], row.bitmap_position))
            .unwrap(),
        139
    );
    assert!(meta(&f, 1).is_some());
    assert!(meta(&f, 140).is_some());
    assert!(meta(&f, 200).is_some());
}

#[test]
fn a_corrupt_derived_count_does_not_block_ack_or_discard_a_siblings_copy() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 201, Wake::NONE));
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, f.slots[0]);
            let row: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            crate::slot_counts::repair(tx, f.allocation, f.slots[0], row.bitmap_position, 0)
        })
        .unwrap()
        .into_outcome();
    ack(&f, 0, 201, AckDisposition::REJECTED);
    assert_eq!(meta(&f, 201).unwrap().pending_bitmap.count_ones(), 1);
    assert!(!meta(&f, 201).unwrap().holder_evidence);
    assert_eq!(
        f.store
            .audit_slot_counts(f.clock, f.allocation, f.slots[0])
            .unwrap()
            .into_outcome(),
        Some(0)
    );
}
