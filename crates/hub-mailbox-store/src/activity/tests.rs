//! Idle readers generate no backend writes, syncs or durable clock-floor updates.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{
    capacity::{BackendEvent, FaultHook},
    put::tests::{copy_request, submit},
    records::fixtures::{publication, publish},
    schema, tables,
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    mailbox_next::{
        copy::Wake,
        ids::{CopyId, GrantId},
        inbox::{Get, Pending},
        ops::FrameKind,
        records::RecordKind,
        requests::{Auth, AuthRole, RecordGet, Status},
        storage_types::slots::{SlotRecord, SlotState},
    },
    wire::Ed25519Signature,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn monitor(fixture: &Fixture) -> (Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let writes = Arc::new(AtomicUsize::new(0));
    let syncs = Arc::new(AtomicUsize::new(0));
    let counts = (Arc::clone(&writes), Arc::clone(&syncs));
    let hook: FaultHook = Arc::new(move |event| {
        match event {
            BackendEvent::BeforeWrite | BackendEvent::BeforeResize => {
                counts.0.fetch_add(1, Ordering::SeqCst);
            }
            BackendEvent::AfterSync => {
                counts.1.fetch_add(1, Ordering::SeqCst);
            }
            BackendEvent::BeforeSync => {}
        }
        Ok(())
    });
    fixture
        .store
        .message_disk
        .set_fault_hook(Some(Arc::clone(&hook)))
        .unwrap();
    fixture
        .store
        .ledger_disk
        .set_fault_hook(Some(hook))
        .unwrap();
    (writes, syncs)
}

fn pending(fixture: &Fixture) {
    let reply = fixture
        .store
        .pending(
            fixture.clock,
            &fixture.actors[0],
            &fixture.context(0, 90),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(reply.items.len(), 1);
}

fn row(fixture: &Fixture) -> SlotRecord {
    fixture
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::SLOTS,
                &schema::slot_key(fixture.allocation, fixture.slots[0]),
            )?
            .unwrap())
        })
        .unwrap()
}

fn clock_floor(fixture: &Fixture) -> Vec<u8> {
    fixture
        .store
        .read(|tx| Ok(tables::raw_get(tx, schema::META, b"clock_floor")?.unwrap()))
        .unwrap()
}

#[test]
fn active_same_day_pending_get_status_record_and_auth_never_commit() {
    let mut fixture = Fixture::new(1);
    submit(&fixture, &copy_request(&fixture, 33, Wake::NONE));
    publish(
        &fixture,
        &publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![7; 49]]),
    );
    pending(&fixture);
    assert_eq!(row(&fixture).state, SlotState::ACTIVE);
    let previous_floor = clock_floor(&fixture);
    let previous_day = row(&fixture).last_seen_day;
    let (writes, syncs) = monitor(&fixture);
    fixture.clock.wall_ms += 10_000;
    fixture.clock.monotonic_ms += 10_000;
    for _ in 0..3 {
        pending(&fixture);
        let get = fixture
            .store
            .get(
                fixture.clock,
                &fixture.actors[0],
                &fixture.context(0, 91),
                &Get {
                    ids: BoundedVec::new(vec![CopyId::from_bytes([33; 32])]).unwrap(),
                    byte_budget: 1_048_576,
                    ext: Default::default(),
                },
            )
            .unwrap();
        assert!(get[0].as_ref().unwrap().copy.is_some());
        for own in [false, true] {
            let context = fixture.context(0, 92);
            let mut status = Status {
                grant_id: if own {
                    GrantId::from_bytes([0; 16])
                } else {
                    fixture.grant_id
                },
                ids: BoundedVec::new(vec![CopyId::from_bytes([33; 32])]).unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            let key = if own {
                &fixture.slot_keys[0]
            } else {
                &fixture.writer
            };
            status.signature = key
                .sign_command(
                    &context.exporter,
                    &context.request_id,
                    FrameKind::STATUS.code(),
                    &status.unsigned_bytes().unwrap(),
                )
                .unwrap();
            fixture
                .store
                .status(
                    fixture.clock,
                    own.then_some(&fixture.actors[0]),
                    &context,
                    &status,
                )
                .unwrap();
        }
        let page = fixture
            .store
            .record_get(
                fixture.clock,
                Some(&fixture.actors[0]),
                &fixture.context(0, 93),
                &RecordGet {
                    kind: RecordKind::RECOVERY,
                    record_id: None,
                    page_index: 0,
                    read_proof: None,
                    ext: Default::default(),
                },
            )
            .unwrap();
        assert_eq!(page.page.as_slice(), &[7; 49]);
        let context = fixture.context(0, 94);
        let mut auth = Auth {
            role: AuthRole::SLOT,
            allocation: fixture.allocation,
            slot: fixture.slots[0],
            activation: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        auth.signature = fixture.slot_keys[0]
            .sign_command(
                &context.exporter,
                &context.request_id,
                FrameKind::AUTH.code(),
                &auth.unsigned_bytes().unwrap(),
            )
            .unwrap();
        assert_eq!(
            fixture
                .store
                .authenticate(&context, &auth, fixture.clock)
                .unwrap()
                .0
                .slot(),
            Some(fixture.slots[0])
        );
    }
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    assert_eq!(syncs.load(Ordering::SeqCst), 0);
    assert_eq!(clock_floor(&fixture), previous_floor);
    assert_eq!(row(&fixture).last_seen_day, previous_day);
}

#[test]
fn day_advance_commits_one_activity_touch_then_repeated_reads_stay_read_only() {
    let mut fixture = Fixture::new(1);
    submit(&fixture, &copy_request(&fixture, 33, Wake::NONE));
    pending(&fixture);
    let (writes, syncs) = monitor(&fixture);
    fixture.clock.wall_ms += 86_400_000;
    fixture.clock.monotonic_ms += 86_400_000;
    pending(&fixture);
    let committed = (writes.load(Ordering::SeqCst), syncs.load(Ordering::SeqCst));
    assert!(committed.0 > 0);
    assert!(committed.1 > 0);
    assert_eq!(
        u64::from(row(&fixture).last_seen_day),
        fixture.clock.wall_ms / 86_400_000
    );
    for _ in 0..3 {
        pending(&fixture);
    }
    assert_eq!(writes.load(Ordering::SeqCst), committed.0);
    assert_eq!(syncs.load(Ordering::SeqCst), committed.1);
}
