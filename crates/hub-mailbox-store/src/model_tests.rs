//! Seeded production-transition oracle: 100,000 short staged schedules, not crash evidence.
//!
//! Each schedule starts from the same real redb image and uses the production
//! disposable transaction layer. No per-step fsync is claimed; public control
//! schedules below and the separate killed-process tests cover those boundaries.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod multi_copy;
mod public;
mod state;
use crate::{
    StoreError, counters, data, dormancy, eviction, put::Placement, quota::Scope, schema, tables,
    test_support::Fixture, transaction::WriteTransaction,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        grants::{Grant, GrantKind},
        ids::CopyId,
        inbox::{Ack, AckDisposition, AckEntry},
        storage_types::{
            control_rows::StoredGrant,
            data_rows::PoolKind,
            slots::{SlotRecord, SlotState},
        },
    },
};
use state::{Model, Residence};

fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}
fn slot(tx: &WriteTransaction, f: &Fixture, index: usize) -> SlotRecord {
    tables::get(
        tx,
        schema::SLOTS,
        &schema::slot_key(f.allocation, f.slots[index]),
    )
    .unwrap()
    .unwrap()
}
fn assert_matches(
    tx: &WriteTransaction,
    f: &Fixture,
    model: &Model,
    positions: &[u8],
    copy: &Copy,
    seed: u64,
    step: usize,
) {
    let id = copy.header.decode().unwrap().copy_id;
    assert_eq!(
        data::retained(tx, id, model.now).unwrap(),
        model.residence != Residence::Absent,
        "seed {seed}, step {step}"
    );
    let row = data::metadata(tx, id).unwrap();
    assert_eq!(
        row.is_some(),
        model.residence == Residence::Resident,
        "seed {seed}, step {step}"
    );
    if let Some(row) = row {
        let expected = positions
            .iter()
            .enumerate()
            .filter(|(i, _)| model.pending & (1 << i) != 0)
            .fold(0, |bits, (_, position)| bits | (1 << position));
        assert_eq!(row.pending_bitmap, expected, "seed {seed}, step {step}");
        assert_eq!(row.holder_evidence, model.holder);
        assert_eq!(
            tables::raw_get(tx, schema::COPY_BODIES, id.as_bytes())
                .unwrap()
                .unwrap(),
            encode_canonical_body(copy).unwrap()
        );
    }
    let usage = data::scope_usage(tx, Scope::Allocation(f.allocation)).unwrap();
    let live = u32::from(model.residence == Residence::Resident);
    assert_eq!(usage.items, live);
    assert_eq!(usage.bytes, u64::from(live) * 1536);
    assert_eq!(
        data::scope_usage(tx, Scope::Grant(f.grant_id))
            .unwrap()
            .items,
        live
    );
    assert_eq!(
        counters::global(tx).unwrap().terminal_entries,
        u64::from(model.residence != Residence::Absent)
    );
    for index in 0..3 {
        let row = slot(tx, f, index);
        assert_eq!(
            crate::slot_counts::count(tx, f.allocation, f.slots[index], row.bitmap_position)
                .unwrap(),
            u32::from(live != 0 && model.pending & (1 << index) != 0)
        );
        let state = match model.states[index] {
            0 => SlotState::ACTIVE,
            1 => SlotState::DORMANT,
            _ => SlotState::REACTIVATING,
        };
        assert_eq!(row.state, state);
    }
}

#[test]
#[ignore = "100,000 seeded stress schedules; run explicitly at a review gate"]
fn one_hundred_thousand_seeded_schedules_match_real_staged_custody() {
    let f = Fixture::new(3);
    for _ in 0..3 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    let tx = WriteTransaction::new(f.store.db.begin_write().unwrap()).unwrap();
    let positions = (0..3)
        .map(|index| slot(&tx, &f, index).bitmap_position)
        .collect::<Vec<_>>();
    let stored: StoredGrant = tables::get(
        &tx,
        schema::GRANTS,
        &schema::grant_key(GrantKind::WRITE, f.grant_id),
    )
    .unwrap()
    .unwrap();
    let update = stored.update.decode().unwrap();
    let grant: Grant = hub_core::codec::decode_canonical_body(update.payload.as_slice()).unwrap();
    let plan = f.roster.plan.decode().unwrap();
    let copy = Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([200; 32]),
            grant_id: f.grant_id,
            epoch: 1,
            not_after: f.clock.wall_ms + 1000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [1; 32],
        ciphertext: BoundedBytes::new(vec![2; 1024]).unwrap(),
        ext: Default::default(),
    };
    let fence = data::fence(copy.header.decode().unwrap().not_after).unwrap();
    let mut coverage = [0_u32; 8];
    for seed in 1..=100_000_u64 {
        if seed % 10_000 == 0 {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "mailbox custody model: {seed}/100000 seeds"
            );
        }
        let mut rng = seed.wrapping_mul(0x9e3779b97f4a7c15);
        let mut model = Model::new(f.clock.wall_ms);
        let place = || Placement {
            allocation: f.allocation,
            plan: &plan,
            epoch: 1,
            author_slot: None,
            grant: Some(&grant),
            pool: PoolKind::ORDINARY,
            sender: None,
            writer: None,
        };
        f.store
            .admit_copy_tx(
                &tx,
                &CanonicalBytes::<Copy, 278762>::from_value(&copy).unwrap(),
                place(),
                model.now,
            )
            .unwrap();
        assert_matches(&tx, &f, &model, &positions, &copy, seed, 0);
        for step in 1..=4 {
            let draw = random(&mut rng);
            let operation = (draw % 8) as usize;
            let index = ((draw >> 8) % 3) as usize;
            coverage[operation] += 1;
            match operation {
                0 | 1 => {
                    // A lost response is recovered through the real idempotent admission path.
                    let outcome = f.store.admit_copy_tx(
                        &tx,
                        &CanonicalBytes::<Copy, 278762>::from_value(&copy).unwrap(),
                        place(),
                        model.now,
                    );
                    if model.residence == Residence::Absent {
                        assert!(matches!(outcome, Err(StoreError::Expired)));
                    } else {
                        outcome.unwrap();
                    }
                }
                2 | 3 => {
                    let disposition = if operation == 2 {
                        AckDisposition::STORED
                    } else {
                        AckDisposition::REJECTED
                    };
                    let ack = Ack {
                        entries: BoundedVec::new(vec![
                            CanonicalBytes::from_value(&AckEntry {
                                copy_id: CopyId::from_bytes([200; 32]),
                                disposition,
                                ext: Default::default(),
                            })
                            .unwrap(),
                        ])
                        .unwrap(),
                        ext: Default::default(),
                    };
                    f.store
                        .ack_tx(
                            &tx,
                            &f.actors[index],
                            &f.context(index, 90),
                            &ack,
                            model.now,
                        )
                        .unwrap();
                    model.ack(index, operation == 2);
                }
                4 => {
                    let outcome = eviction::ensure(
                        &tx,
                        Scope::Grant(f.grant_id),
                        1,
                        1536,
                        1536,
                        0,
                        &mut eviction::Budget::new(),
                    );
                    let refused = model.residence == Residence::Resident && !model.holder;
                    if refused {
                        assert!(matches!(outcome, Err(StoreError::Quota)));
                    } else {
                        outcome.unwrap();
                        model.evict();
                    }
                }
                5 => {
                    model.now = fence + 1;
                    f.store.sweep_expired_tx(&tx, model.now).unwrap();
                    model.expire();
                }
                6 => {
                    let index = index % 2; // The third slot remains the protected eligible slot.
                    if model.states[index] == 0 {
                        dormancy::find_dormant_start(
                            &tx,
                            f.allocation,
                            f.slots[index],
                            slot(&tx, &f, index),
                        )
                        .unwrap();
                        dormancy::clear_slot_turn_tx(&tx, f.allocation, f.slots[index]).unwrap();
                        model.dormant(index);
                    }
                }
                _ => {
                    dormancy::touch_slot_tx(&tx, f.allocation, f.slots[index], model.now).unwrap();
                    dormancy::backfill_slot_tx(&tx, f.allocation, f.slots[index], model.now)
                        .unwrap();
                    model.reactivate(index);
                }
            }
            assert_matches(&tx, &f, &model, &positions, &copy, seed, step);
        }
        if seed <= 1_000 {
            tx.reject_request().unwrap();
            f.store
                .admit_copy_tx(
                    &tx,
                    &CanonicalBytes::<Copy, 278762>::from_value(&copy).unwrap(),
                    place(),
                    f.clock.wall_ms,
                )
                .unwrap();
            let row = data::metadata(&tx, CopyId::from_bytes([200; 32]))
                .unwrap()
                .unwrap();
            let mut opaque = encode_canonical_body(&row).unwrap();
            opaque.extend_from_slice(&[3, 3, 1, seed.to_le_bytes()[0]]);
            tables::raw_put(&tx, schema::COPY_META, &[200; 32], &opaque).unwrap();
            let pending = hub_core::mailbox::inbox::Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            };
            let reply = f
                .store
                .pending_tx(
                    &tx,
                    &f.actors[0],
                    &f.context(0, 99),
                    &pending,
                    f.clock.wall_ms,
                )
                .unwrap();
            assert!(reply.items.is_empty());
            assert_eq!(reply.next_after, 1);
            assert_eq!(
                tables::raw_get(&tx, schema::COPY_META, &[200; 32])
                    .unwrap()
                    .unwrap(),
                opaque
            );
            assert_eq!(
                counters::allocation_usage(&tx, f.allocation)
                    .unwrap()
                    .resident_items,
                1
            );
        }
        tx.reject_request().unwrap(); // Independent next schedule, without a disk durability claim.
    }
    assert!(
        coverage.iter().all(|count| *count > 40_000),
        "all seeded operation families must run"
    );
}
