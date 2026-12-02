//! Real mixed grant batches retain opaque decisions, report conflicts and preserve independent progress.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{bounded::BoundedBytes, mailbox::ops::FrameKind, wire::Ed25519Signature};

pub(super) fn known(
    f: &Fixture,
    id: u8,
    revision: u32,
    state: GrantState,
) -> CanonicalBytes<GrantUpdate, 219> {
    let grant = Grant {
        id: hub_core::mailbox::allocation_binding::grant_id(f.allocation, &[id; 32]).unwrap(),
        write_key: f.writer.public_key().into_bytes(),
        revision,
        max_items: 100,
        max_bytes: 65536,
        message_wakes_per_hour: 2,
        call_wakes_per_hour: 1,
        state,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new([id; 32]),
    })
    .unwrap()
}

fn future(f: &Fixture) -> CanonicalBytes<GrantUpdate, 219> {
    let mut bytes = known(f, 78, 1, GrantState::ACTIVE).as_bytes().to_vec();
    bytes[0] = 77;
    CanonicalBytes::from_bytes_preserving_unknown(bytes).unwrap()
}

#[test]
fn repeated_grant_batch_reactivates_dormant_author_and_refreshes_last_seen() {
    use hub_core::mailbox::{
        inbox::Pending,
        storage_types::slots::{SlotRecord, SlotState},
    };
    const DAY: u64 = 86_400_000;
    let mut f = Fixture::new(2);
    let request = GrantBatch {
        grants: BoundedVec::new(vec![known(&f, 77, 1, GrantState::ACTIVE)]).unwrap(),
        ext: Default::default(),
    };
    f.store
        .grant_batch(&f.actors[0], &f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    for _ in 0..4 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    f.clock.wall_ms += 15 * DAY;
    f.clock.monotonic_ms += 15 * DAY;
    f.store
        .pending(
            f.clock,
            &f.actors[1],
            &f.context(1, 31),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    for _ in 0..8 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let slot = f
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
    assert_eq!(slot.state, SlotState::DORMANT);
    for request_id in [32, 33] {
        f.store
            .grant_batch(&f.actors[0], &f.context(0, request_id), &request, f.clock)
            .unwrap()
            .into_outcome();
        let slot = f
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
        assert_eq!(slot.state, SlotState::REACTIVATING);
        assert_eq!(u64::from(slot.last_seen_day), f.clock.wall_ms / DAY);
        f.clock.wall_ms += DAY;
        f.clock.monotonic_ms += DAY;
    }
}

#[test]
fn mixed_unknown_batch_counts_commits_and_replays_without_rights() {
    let f = Fixture::new(1);
    let opaque = future(&f);
    let request = GrantBatch {
        grants: BoundedVec::new(vec![known(&f, 77, 2, GrantState::ACTIVE), opaque.clone()])
            .unwrap(),
        ext: Default::default(),
    };
    let first = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 10), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(first.results.len(), 2);
    assert!(
        first
            .results
            .as_slice()
            .iter()
            .all(|value| value.decode().unwrap().state == GrantResultState::APPLIED)
    );
    let stored: StoredGrant = f
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(
                    GrantKind::from_code(77).unwrap(),
                    hub_core::mailbox::allocation_binding::grant_id(f.allocation, &[78; 32])
                        .unwrap(),
                ),
            )?
            .unwrap())
        })
        .unwrap();
    assert_eq!(stored.update.as_bytes(), opaque.as_bytes());
    let usage: ControlUsage = f
        .store
        .read(|tx| Ok(tables::get(tx, schema::USAGE, &usage_key(f.allocation))?.unwrap()))
        .unwrap();
    assert_eq!((usage.active, usage.retired), (1, 1));
    let replay = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 11), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(first.digest, replay.digest);
    assert!(
        replay
            .results
            .as_slice()
            .iter()
            .all(|value| value.decode().unwrap().state == GrantResultState::STALE)
    );
    let mut changed = opaque.as_bytes().to_vec();
    changed[18] ^= 1;
    let batch = GrantBatch {
        grants: BoundedVec::new(vec![
            known(&f, 79, 1, GrantState::ACTIVE),
            CanonicalBytes::from_bytes_preserving_unknown(changed).unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let result = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 12), &batch, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(
        result.results.as_slice()[0].decode().unwrap().state,
        GrantResultState::APPLIED
    );
    assert_eq!(
        result.results.as_slice()[1].decode().unwrap().state,
        GrantResultState::CONFLICT
    );
    assert_ne!(result.digest, first.digest);
    let f = f.reopen();
    assert_eq!(
        f.store
            .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
            .unwrap(),
        result.digest
    );
}

#[test]
fn unknown_known_kind_policy_and_revocation_fail_each_writer_authorization() {
    let f = Fixture::new(1);
    let mut carrier = known(&f, 78, 1, GrantState::ACTIVE).decode().unwrap();
    let mut bytes = carrier.payload.as_slice().to_vec();
    *bytes.last_mut().unwrap() = 77;
    carrier.payload = BoundedBytes::new(bytes).unwrap();
    let mut raw = known(&f, 78, 1, GrantState::ACTIVE).as_bytes().to_vec();
    let offset = 1 + 16 + 1 + carrier.payload.len() - 1;
    raw[offset] = 77;
    let unknown = CanonicalBytes::from_bytes_preserving_unknown(raw).unwrap();
    let request = GrantBatch {
        grants: BoundedVec::new(vec![known(&f, 77, 2, GrantState::REVOKED), unknown]).unwrap(),
        ext: Default::default(),
    };
    f.store
        .grant_batch(&f.actors[0], &f.context(0, 10), &request, f.clock)
        .unwrap()
        .into_outcome();
    for grant in [77, 78] {
        assert!(matches!(
            f.store.read(|tx| f.store.authorize_writer(
                tx,
                None,
                &f.context(0, 11),
                hub_core::mailbox::allocation_binding::grant_id(f.allocation, &[grant; 32])
                    .unwrap(),
                (
                    FrameKind::PUT,
                    b"unused",
                    Ed25519Signature::from_bytes([0; 64])
                )
            )),
            Err(StoreError::Denied)
        ));
    }
    let usage: ControlUsage = f
        .store
        .read(|tx| Ok(tables::get(tx, schema::USAGE, &usage_key(f.allocation))?.unwrap()))
        .unwrap();
    // The opaque decision stays retired; the revoked contact left and raised the floor.
    assert_eq!((usage.active, usage.retired), (0, 1));
    assert_eq!(usage.ext.grant_floor, Some(2));
}

/// SRV-06: the per-allocation control budget held about 74,000 real grant
/// rows (16 MiB), so it refused new contacts before the ledger's own
/// 98,304-decision bound. It now holds the whole ledger at its largest rows.
#[test]
fn the_control_budget_holds_the_whole_grant_ledger() {
    let f = Fixture::new(1);
    let row: StoredGrant = f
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
    let real = grant_charge(&row).unwrap();
    let ledger = real * hub_core::mailbox::grants::MAX_GRANT_DECISIONS as u64;
    assert!(ledger > 16 * 1024 * 1024, "the old budget was too small");
    assert!(ledger < f.store.config().control_bytes_per_allocation);
}
