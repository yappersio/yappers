//! Dormant return cancels an unfinished clear; idle-day boundaries remain exact.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{ack, copy_request, submit},
    test_support::Fixture,
};
use hub_core::{
    mailbox_next::{
        copy::Wake,
        inbox::{AckDisposition, Pending},
        ops::FrameKind,
        requests::{Auth, AuthRole},
    },
    wire::Ed25519Signature,
};

fn pending(f: &Fixture, slot: usize) {
    f.store
        .pending(
            f.clock,
            &f.actors[slot],
            &f.context(slot, 91),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
}
fn row(f: &Fixture, index: usize) -> SlotRecord {
    f.store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[index]),
            )?
            .unwrap())
        })
        .unwrap()
}

#[test]
fn dormancy_requires_fourteen_complete_utc_days() {
    let mut f = Fixture::new(2);
    f.clock.wall_ms += 14 * DAY_MS;
    f.clock.monotonic_ms += 14 * DAY_MS;
    for _ in 0..4 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    assert_eq!(row(&f, 0).state, SlotState::ACTIVE);
    assert_eq!(row(&f, 1).state, SlotState::ACTIVE);
    f.clock.wall_ms += DAY_MS;
    f.clock.monotonic_ms += DAY_MS;
    pending(&f, 0);
    for _ in 0..4 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    assert_eq!(row(&f, 0).state, SlotState::ACTIVE);
    assert_eq!(row(&f, 1).state, SlotState::DORMANT);
}

#[test]
fn auth_pending_and_ack_can_return_mid_clear_without_waiting_for_maintenance() {
    for operation in 0..3 {
        let mut f = Fixture::new(2);
        for id in 1..=140 {
            if id == 121 {
                f.clock.wall_ms += 60_000;
                f.clock.monotonic_ms += 60_000;
            }
            submit(&f, &copy_request(&f, id, Wake::NONE));
        }
        f.clock.wall_ms += 15 * DAY_MS;
        f.clock.monotonic_ms += 15 * DAY_MS;
        pending(&f, 0);
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
        assert_eq!(row(&f, 1).state, SlotState::DORMANT);
        let key = progress_key(b"clear", f.allocation, f.slots[1]);
        let cursor: ClearProgress = f
            .store
            .read(|tx| Ok(tables::get(tx, schema::MAINTENANCE, &key)?.unwrap()))
            .unwrap();
        assert_eq!(cursor.next_sequence, 129);
        f = f.reopen();
        match operation {
            0 => {
                let context = f.context(1, 92);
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
            }
            1 => pending(&f, 1),
            _ => ack(&f, 1, 140, AckDisposition::NOT_ADDRESSED),
        }
        assert_eq!(row(&f, 1).state, SlotState::REACTIVATING);
        assert!(
            f.store
                .read(|tx| tables::raw_get(tx, schema::MAINTENANCE, &key))
                .unwrap()
                .is_none()
        );
        assert_eq!(row(&f, 1).replay_from_seq, 1);
        for _ in 0..4 {
            f.store
                .maintain_slots(f.clock, f.allocation)
                .unwrap()
                .into_outcome();
        }
        assert_eq!(row(&f, 1).state, SlotState::ACTIVE);
    }
}

#[test]
fn opaque_backfill_does_not_starve_another_slots_dormancy() {
    let mut f = Fixture::new(3);
    submit(&f, &copy_request(&f, 51, Wake::NONE));
    let original = f
        .store
        .read(|tx| Ok(tables::raw_get(tx, schema::COPY_META, &[51; 32])?.unwrap()))
        .unwrap();
    let mut opaque = original.clone();
    opaque.extend_from_slice(&[3, 3, 1, 9]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::COPY_META, &[51; 32], &opaque)?;
            let key = schema::slot_key(f.allocation, f.slots[1]);
            let mut slot: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            slot.state = SlotState::REACTIVATING;
            slot.backfill = Some(CanonicalBytes::from_value(&BackfillProgress {
                next_sequence: 1,
                captured_tail: 1,
                ext: Default::default(),
            })?);
            tables::put(tx, schema::SLOTS, &key, &slot)
        })
        .unwrap()
        .into_outcome();
    f.clock.wall_ms += 15 * DAY_MS;
    f.clock.monotonic_ms += 15 * DAY_MS;
    pending(&f, 0);
    f.store
        .write(f.clock, false, |tx, now| {
            backfill_slot_tx(tx, f.allocation, f.slots[1], now)
        })
        .unwrap()
        .into_outcome();
    assert_eq!(row(&f, 1).state, SlotState::ACTIVE);
    for _ in 0..8 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    assert_eq!(row(&f, 2).state, SlotState::DORMANT);
}
