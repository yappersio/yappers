//! Root replay floors, epoch resets and per-operation revocation use real durable stores.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedVec,
    mailbox_next::{
        grants::{GrantKind, GrantUpdate},
        ids::GrantId,
        requests::GrantBatch,
    },
};

pub(super) fn signed_mutation(
    f: &Fixture,
    roster: RootSlotRoster,
    actor: usize,
    kind: FrameKind,
) -> ControlMutation {
    let roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: f.slots[actor],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let context = f.context(actor, 30);
    request.signature = f.slot_keys[actor]
        .sign_command(
            &context.exporter,
            &context.request_id,
            kind.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    request
}

#[test]
fn removal_revokes_existing_actor_on_every_operation_and_old_roster_never_returns() {
    let f = Fixture::new(2);
    let mut newer = f.roster.clone();
    newer.revision += 1;
    newer.slots = BoundedVec::new(
        newer
            .slots
            .as_slice()
            .iter()
            .filter(|slot| slot.decode().unwrap().slot != f.slots[0])
            .cloned()
            .collect(),
    )
    .unwrap();
    let request = signed_mutation(&f, newer, 1, FrameKind::SLOT_SET);
    f.store
        .slot_set(&f.context(1, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Auth)
    ));
    assert!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[1], &f.context(1, 31)))
            .is_ok()
    );
    let stale = signed_mutation(&f, f.roster.clone(), 1, FrameKind::ALLOCATE);
    assert!(matches!(
        f.store.allocate(&f.context(1, 30), &stale, f.clock),
        Err(StoreError::Stale)
    ));
    let mut conflict = request.roster.decode().unwrap();
    conflict.epoch += 1;
    let conflict = signed_mutation(&f, conflict, 1, FrameKind::ALLOCATE);
    assert!(matches!(
        f.store.allocate(&f.context(1, 30), &conflict, f.clock),
        Err(StoreError::Conflict)
    ));
    let row: hub_core::mailbox_next::storage_types::control_rows::StoredGrant = f
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, GrantId::from_bytes([77; 16])),
            )?
            .unwrap())
        })
        .unwrap();
    let request = GrantBatch {
        grants: BoundedVec::<CanonicalBytes<GrantUpdate, 219>, 64>::new(vec![row.update]).unwrap(),
        ext: Default::default(),
    };
    assert!(matches!(
        f.store
            .grant_batch(&f.actors[0], &f.context(0, 32), &request, f.clock),
        Err(StoreError::Auth)
    ));
}

#[test]
fn ledger_commits_before_message_publication_and_exact_replay_repairs_the_fence() {
    let mut f = Fixture::new(1);
    let mut newer = f.roster.clone();
    newer.revision += 1;
    let request = signed_mutation(&f, newer, 0, FrameKind::SLOT_SET);
    let original_limit = f.store.config.control_bytes;
    f.store.config.control_bytes = 0;
    assert!(matches!(
        f.store.slot_set(&f.context(0, 30), &request, f.clock),
        Err(StoreError::Full)
    ));
    let ledger = f.store.ledger.begin_read().unwrap();
    let floor: AdmissionLedger =
        tables::get(&ledger, schema::ADMISSION_LEDGER, f.allocation.as_bytes())
            .unwrap()
            .unwrap();
    assert_eq!(floor.roster_revision, 2);
    drop(ledger);
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Rebuild)
    ));
    f.store.config.control_bytes = original_limit;
    let f = f.reopen();
    let result = f
        .store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(result.state, ControlState::APPLIED);
    assert!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31)))
            .is_ok()
    );
    assert_eq!(
        f.store
            .slot_set(&f.context(0, 30), &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::REPLAY
    );
}

#[test]
fn reset_requires_recovery_possession_and_current_epoch_grants() {
    let f = Fixture::new(1);
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.epoch += 1;
    let roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 40);
    let mut request = Reset {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        expected_revision: 1,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::RESET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(f.store.reset(&context, &request, f.clock).is_err());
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
    f.store
        .reset(&context, &request, f.clock)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store.read(|tx| f.store.authorize_writer(
            tx,
            None,
            &context,
            f.grant_id,
            (
                FrameKind::PUT,
                b"old epoch",
                Ed25519Signature::from_bytes([0; 64])
            )
        )),
        Err(StoreError::Denied)
    ));
    assert_eq!(
        f.store
            .reset(&context, &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::REPLAY
    );
}

#[test]
fn root_revocation_continues_when_wall_clock_health_freezes_admission() {
    let f = Fixture::new(2);
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .as_slice()
            .iter()
            .filter(|slot| slot.decode().unwrap().slot != f.slots[0])
            .cloned()
            .collect(),
    )
    .unwrap();
    let request = signed_mutation(&f, roster, 1, FrameKind::SLOT_SET);
    let unhealthy = ClockSample {
        wall_ms: f.clock.wall_ms + 600_000,
        monotonic_ms: f.clock.monotonic_ms,
    };
    assert!(f.store.time_for_reply(unhealthy).unwrap().is_none());
    f.store
        .slot_set(&f.context(1, 30), &request, unhealthy)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Auth)
    ));
    let mut other_connection = f.context(1, 32);
    other_connection.exporter = [99; 32];
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[1], &other_connection)),
        Err(StoreError::Auth)
    ));
}
