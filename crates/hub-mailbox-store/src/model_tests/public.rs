//! 256 independent public-API schedules cover control, normal restart and lost replies.
//! Child-process termination tests separately establish crash durability.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use crate::{
    StoreError, data,
    put::tests::{ack, copy_request, meta},
    schema, tables,
    test_support::Fixture,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        copy::Wake,
        grants::{Grant, GrantKind, GrantUpdate},
        ids::CopyId,
        inbox::{AckDisposition, Pending},
        ops::FrameKind,
        provisioning::RootSlotRoster,
        replies::{ControlState, StatusState},
        requests::{ControlMutation, GrantBatch, Reset, Status},
        storage_types::control_rows::StoredGrant,
    },
    wire::Ed25519Signature,
};

fn status(f: &Fixture) -> crate::Result<StatusState> {
    let context = f.context(0, 91);
    let mut request = Status {
        grant_id: f.grant_id,
        ids: BoundedVec::new(vec![CopyId::from_bytes([200; 32])]).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f
        .writer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::STATUS.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    Ok(f.store
        .status(f.clock, None, &context, &request)?
        .states
        .as_slice()[0])
}
fn publish(f: &mut Fixture, roster: RootSlotRoster) {
    let roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 92);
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
    assert_eq!(
        f.store
            .slot_set(&context, &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    f.roster = roster;
}
fn reset(f: &mut Fixture) {
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.epoch += 1;
    let roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 93);
    let mut request = Reset {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        expected_revision: f.roster.revision,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f
        .recovery
        .recovery_signing()
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::RESET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(
        f.store
            .reset(&context, &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    f.roster = roster;
}
fn republish_grant(f: &Fixture) {
    let stored: StoredGrant = f
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, f.grant_id),
            )?
            .unwrap())
        })
        .unwrap();
    let old = stored.update.decode().unwrap();
    let mut grant: Grant = decode_canonical_body(old.payload.as_slice()).unwrap();
    grant.revision += 1;
    let update = GrantUpdate {
        kind: GrantKind::WRITE,
        id: f.grant_id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: old.ext,
    };
    f.store
        .grant_batch(
            &f.actors[0],
            &f.context(0, 94),
            &GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
}

#[test]
fn four_exhaustive_public_control_and_restart_schedules() {
    for case in 0..4 {
        let removed = 1 + case / 2;
        let stored = case % 2 != 0;
        let mut f = Fixture::new(3);
        for _ in 0..3 {
            let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
        }
        let original_slots = f.roster.slots.clone();
        let request = copy_request(&f, 200, Wake::NONE);
        // Drop the successful response: the next public Status must recover admission.
        let _ = f
            .store
            .put(f.clock, None, &f.context(0, 50), &request)
            .unwrap();
        assert_eq!(status(&f).unwrap(), StatusState::COMMITTED, "case {case}");
        ack(
            &f,
            0,
            200,
            if stored {
                AckDisposition::STORED
            } else {
                AckDisposition::REJECTED
            },
        );
        assert_eq!(meta(&f, 200).unwrap().pending_bitmap.count_ones(), 2);
        assert_eq!(meta(&f, 200).unwrap().holder_evidence, stored);
        let mut roster = f.roster.clone();
        roster.revision += 1;
        roster.slots = BoundedVec::new(
            roster
                .slots
                .into_inner()
                .into_iter()
                .filter(|bytes| bytes.decode().unwrap().slot != f.slots[removed])
                .collect(),
        )
        .unwrap();
        publish(&mut f, roster);
        for _ in 0..4 {
            let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
        }
        assert_eq!(meta(&f, 200).unwrap().pending_bitmap.count_ones(), 1);
        let request_pending = Pending {
            after_seq: 0,
            limit: 64,
            ext: Default::default(),
        };
        assert!(matches!(
            f.store.pending(
                f.clock,
                &f.actors[removed],
                &f.context(removed, 95),
                &request_pending
            ),
            Err(StoreError::Auth)
        ));
        let mut roster = f.roster.clone();
        roster.revision += 1;
        roster.slots = original_slots;
        publish(&mut f, roster);
        assert_eq!(
            f.store
                .pending(
                    f.clock,
                    &f.actors[removed],
                    &f.context(removed, 96),
                    &request_pending
                )
                .unwrap()
                .items
                .len(),
            1
        );
        assert_eq!(meta(&f, 200).unwrap().pending_bitmap.count_ones(), 2);
        f.clock.wall_ms += 15 * 86_400_000;
        f.clock.monotonic_ms += 15 * 86_400_000;
        let _ = f
            .store
            .pending(f.clock, &f.actors[0], &f.context(0, 97), &request_pending)
            .unwrap();
        for _ in 0..8 {
            let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
        }
        // A3 (`data::release_copy_tx`): the remaining slots turned dormant without reading
        // the copy. A STORED copy is released; a copy only declined so far stays, without
        // pending bits, for those slots' backfill until it expires below.
        match meta(&f, 200) {
            None => assert!(stored, "case {case}: the only copy left before its expiry"),
            Some(row) => {
                assert!(!stored, "case {case}: a stored copy stayed");
                assert_eq!(row.pending_bitmap, 0, "case {case}");
                assert!(row.retained_for_backfill, "case {case}");
            }
        }
        assert_eq!(status(&f).unwrap(), StatusState::COMMITTED);
        reset(&mut f);
        assert!(matches!(status(&f), Err(StoreError::Denied)));
        assert!(matches!(
            f.store.put(f.clock, None, &f.context(0, 50), &request),
            Err(StoreError::Denied)
        ));
        f = f.reopen();
        assert!(matches!(status(&f), Err(StoreError::Denied)));
        republish_grant(&f);
        assert_eq!(status(&f).unwrap(), StatusState::COMMITTED);
        f.clock.wall_ms += 16 * 86_400_000;
        f.clock.monotonic_ms += 16 * 86_400_000;
        for _ in 0..2 {
            let _ = f.store.sweep_expired(f.clock).unwrap();
        }
        assert_eq!(status(&f).unwrap(), StatusState::GONE);
        assert!(
            !f.store
                .read(|tx| data::retained(tx, CopyId::from_bytes([200; 32]), f.clock.wall_ms))
                .unwrap()
        );
    }
}
