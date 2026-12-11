//! Real custody transactions preserve first acceptance, isolated ACKs and fences.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        copy::{CopyHeader, SizeClass},
        grants::{GrantKind, GrantUpdate},
        ids::{CopyId, GrantId},
        inbox::{Ack, AckDisposition, AckEntry, Get, Pending},
        replies::{GetState, StatusState},
        requests::GrantBatch,
        storage_types::control_rows::StoredGrant,
    },
    wire::Ed25519Signature,
};

pub(crate) fn copy_request(f: &Fixture, id: u8, wake: Wake) -> Put {
    copy_request_via(f, id, wake, f.grant_id)
}

/// A copy through `grant` (one of the fixture writer's grants).
pub(crate) fn copy_request_via(
    f: &Fixture,
    id: u8,
    wake: Wake,
    grant: hub_core::mailbox::ids::GrantId,
) -> Put {
    copy_request_at(f, id, wake, grant, f.clock.wall_ms)
}

/// A copy through `grant` sent at wall time `wall_ms`.
pub(crate) fn copy_request_at(
    f: &Fixture,
    id: u8,
    wake: Wake,
    grant: hub_core::mailbox::ids::GrantId,
    wall_ms: u64,
) -> Put {
    let copy = Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([id; 32]),
            grant_id: grant,
            epoch: 1,
            not_after: wall_ms + 29 * 86_400_000,
            wake,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; 4096]).unwrap(),
        ext: Default::default(),
    };
    let mut request = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    sign(f, &mut request);
    request
}
pub(crate) fn sign(f: &Fixture, request: &mut Put) {
    let context = f.context(0, 50);
    request.signature = f
        .writer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
}
pub(crate) fn submit(f: &Fixture, request: &Put) {
    let _ = f
        .store
        .put(f.clock, None, &f.context(0, 50), request)
        .unwrap();
}
pub(crate) fn ack(f: &Fixture, slot: usize, id: u8, disposition: AckDisposition) {
    let request = Ack {
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&AckEntry {
                copy_id: CopyId::from_bytes([id; 32]),
                disposition,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let _ = f
        .store
        .ack(f.clock, &f.actors[slot], &f.context(slot, 51), &request)
        .unwrap();
}
fn status(f: &Fixture, id: u8) -> StatusState {
    let context = f.context(0, 52);
    let mut request = Status {
        grant_id: f.grant_id,
        ids: BoundedVec::new(vec![CopyId::from_bytes([id; 32])]).unwrap(),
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
    f.store
        .status(f.clock, None, &context, &request)
        .unwrap()
        .states
        .as_slice()[0]
}
pub(crate) fn meta(f: &Fixture, id: u8) -> Option<CopyMetaRow> {
    f.store
        .read(|tx| data::metadata(tx, CopyId::from_bytes([id; 32])))
        .unwrap()
}

#[test]
fn statistics_bytes_come_from_the_committed_counter() {
    let f = Fixture::new(2);
    let request = copy_request(&f, 13, Wake::NONE);
    submit(&f, &request);
    let stats = f.store.statistics().unwrap();
    let usage = f.store.read(counters::global).unwrap();
    assert!(stats.resident_bytes > 0);
    assert_eq!(stats.resident_bytes, usage.resident_body_bytes);
    ack(&f, 0, 13, AckDisposition::STORED);
    ack(&f, 1, 13, AckDisposition::STORED);
    let stats = f.store.statistics().unwrap();
    assert_eq!(stats.resident_bytes, 0);
    assert_eq!(
        f.store.read(counters::global).unwrap().resident_body_bytes,
        0
    );
}

/// The last ACK is often an active sibling saying NOT_ADDRESSED for a copy addressed to a
/// dormant slot. Without any STORED holder evidence the only body must stay for backfill.
#[test]
fn a_last_not_addressed_ack_keeps_the_only_copy_for_a_dormant_slot() {
    let f = Fixture::new(3);
    let dormant = f.slots[2];
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, dormant);
            let mut row: hub_core::mailbox::storage_types::slots::SlotRecord =
                tables::get(tx, schema::SLOTS, &key)?.unwrap();
            row.state = hub_core::mailbox::storage_types::slots::SlotState::DORMANT;
            tables::put(tx, schema::SLOTS, &key, &row)
        })
        .unwrap()
        .into_outcome();
    submit(&f, &copy_request(&f, 14, Wake::NONE));
    ack(&f, 0, 14, AckDisposition::NOT_ADDRESSED);
    ack(&f, 1, 14, AckDisposition::NOT_ADDRESSED);
    let row = meta(&f, 14).unwrap();
    assert_eq!(row.pending_bitmap, 0);
    assert!(row.retained_for_backfill);
    assert!(!row.holder_evidence);
    f.store
        .read(|tx| {
            assert!(tables::raw_get(tx, schema::COPY_BODIES, &[14; 32])?.is_some());
            assert_eq!(
                crate::order::rows(tx, f.allocation, 0, 8, data::TURN_BYTES)?.len(),
                1,
                "the dormant slot lost its ORDER row"
            );
            Ok(())
        })
        .unwrap();
}

/// F7: a copy every current slot declined, in an allocation with no dormant slot to replay it,
/// can never be read again; it goes instead of pinning quota until it expires.
#[test]
fn a_copy_every_slot_declined_goes_when_no_slot_can_replay_it() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 15, Wake::NONE));
    ack(&f, 0, 15, AckDisposition::NOT_ADDRESSED);
    ack(&f, 1, 15, AckDisposition::REJECTED);
    assert!(meta(&f, 15).is_none());
    assert_eq!(
        f.store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap()
            .resident_items,
        0
    );
}

#[test]
fn ack_is_slot_isolated_and_retained_identity_is_uniform() {
    let f = Fixture::new(2);
    let original = copy_request(&f, 11, Wake::NONE);
    submit(&f, &original);
    let stats = f.store.statistics().unwrap();
    assert_eq!((stats.resident_items, stats.retained_identities), (1, 1));
    let row = meta(&f, 11).unwrap();
    assert_eq!(row.pending_bitmap.count_ones(), 2);
    let usage = f
        .store
        .read(|tx| counters::allocation_usage(tx, f.allocation))
        .unwrap();
    let mut changed = original.clone();
    let mut copy = changed.copy.decode().unwrap();
    copy.ciphertext = BoundedBytes::new(vec![99; 4096]).unwrap();
    changed.copy = CanonicalBytes::from_value(&copy).unwrap();
    sign(&f, &mut changed);
    submit(&f, &changed);
    let stored = f
        .store
        .read(|tx| tables::raw_get(tx, schema::COPY_BODIES, &[11; 32]))
        .unwrap()
        .unwrap();
    assert_eq!(stored, original.copy.as_bytes());
    assert_eq!(
        f.store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap()
            .resident_bytes,
        usage.resident_bytes
    );
    ack(&f, 0, 11, AckDisposition::REJECTED);
    let row = meta(&f, 11).unwrap();
    assert_eq!(row.pending_bitmap.count_ones(), 1);
    assert!(!row.holder_evidence);
    assert_eq!(f.store.statistics().unwrap(), stats);
    ack(&f, 1, 11, AckDisposition::STORED);
    let terminal_stats = f.store.statistics().unwrap();
    assert_eq!(
        (
            terminal_stats.resident_items,
            terminal_stats.retained_identities
        ),
        (0, 1)
    );
    assert_eq!(terminal_stats.terminal_bytes, stats.terminal_bytes);
    assert!(meta(&f, 11).is_none());
    assert_eq!(status(&f, 11), StatusState::COMMITTED);
    submit(&f, &changed);
    assert!(meta(&f, 11).is_none());
    assert_eq!(status(&f, 11), StatusState::COMMITTED);
    assert_eq!(
        f.store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap()
            .resident_items,
        0
    );
}

#[test]
fn own_history_without_a_sibling_creates_only_a_fence() {
    let f = Fixture::new(1);
    let mut request = copy_request(&f, 12, Wake::NONE);
    let mut copy = request.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes([0; 16]);
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    request.copy = CanonicalBytes::from_value(&copy).unwrap();
    let context = f.context(0, 53);
    request.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _ = f
        .store
        .put(f.clock, Some(&f.actors[0]), &context, &request)
        .unwrap();
    assert!(meta(&f, 12).is_none());
    assert!(
        f.store
            .read(|tx| tables::raw_get(
                tx,
                schema::TOMBSTONES,
                &data::tombstone_key(
                    hub_core::mailbox::ids::CopyId::from_bytes([12; 32]),
                    f.allocation
                )
            ))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap()
            .resident_bytes,
        0
    );
}

#[test]
fn quota_evicts_only_holder_backed_oldest_within_the_grant() {
    let f = Fixture::new(2);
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
    let mut update = stored.update.decode().unwrap();
    let mut grant: Grant = decode_canonical_body(update.payload.as_slice()).unwrap();
    grant.revision += 1;
    grant.max_items = 2;
    update.payload = BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap();
    let batch = GrantBatch {
        grants: BoundedVec::new(vec![
            CanonicalBytes::<GrantUpdate, 219>::from_value(&update).unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let _ = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 54), &batch, f.clock)
        .unwrap();
    submit(&f, &copy_request(&f, 21, Wake::NONE));
    submit(&f, &copy_request(&f, 22, Wake::NONE));
    let next = copy_request(&f, 23, Wake::NONE);
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &next),
        Err(StoreError::Quota)
    ));
    ack(&f, 0, 21, AckDisposition::STORED);
    // MB-15: the sibling device still has copy 21 pending, so it stays.
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &next),
        Err(StoreError::Quota)
    ));
    ack(&f, 1, 21, AckDisposition::STORED);
    submit(&f, &next);
    assert!(meta(&f, 21).is_none());
    assert!(meta(&f, 22).is_some());
    assert!(meta(&f, 23).is_some());
    assert_eq!(status(&f, 21), StatusState::COMMITTED);
}

#[test]
fn unknown_metadata_is_parked_without_stopping_pending_or_later_get_ids() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 31, Wake::NONE));
    submit(&f, &copy_request(&f, 32, Wake::NONE));
    let _ = f
        .store
        .write(f.clock, false, |tx, _| {
            let row = data::metadata(tx, CopyId::from_bytes([31; 32]))?.unwrap();
            let mut bytes = encode_canonical_body(&row)?;
            bytes.extend_from_slice(&[3, 3, 1, 9]);
            tables::raw_put(tx, schema::COPY_META, &[31; 32], &bytes)
        })
        .unwrap();
    let pending = f
        .store
        .pending(
            f.clock,
            &f.actors[0],
            &f.context(0, 55),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(pending.items.len(), 1);
    assert_eq!(
        pending.items.as_slice()[0]
            .decode()
            .unwrap()
            .header
            .decode()
            .unwrap()
            .copy_id,
        CopyId::from_bytes([32; 32])
    );
    let get = Get {
        ids: BoundedVec::new(vec![
            CopyId::from_bytes([31; 32]),
            CopyId::from_bytes([32; 32]),
        ])
        .unwrap(),
        byte_budget: 1_048_576,
        ext: Default::default(),
    };
    let results = f
        .store
        .get(f.clock, &f.actors[0], &f.context(0, 56), &get)
        .unwrap();
    assert!(results[0].is_err());
    assert_eq!(results[1].as_ref().unwrap().state, GetState::BODY);
    assert!(results[1].as_ref().unwrap().last);
}

/// Ordinary body growth cannot consume the protected disk headroom; ACKs and
/// expiry still run because their transactions release rather than grow bodies.
#[test]
fn ordinary_body_growth_respects_the_capacity_probe() {
    let free = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = std::sync::Arc::clone(&free);
    let f = Fixture::with_config(1, move |config| {
        config.capacity_probe = Some(std::sync::Arc::new(move |_| {
            Ok(probe.load(std::sync::atomic::Ordering::SeqCst))
        }));
    });
    free.store(1024 * 1024, std::sync::atomic::Ordering::SeqCst);
    let request = copy_request(&f, 71, Wake::NONE);
    assert!(
        f.store
            .put(f.clock, Some(&f.actors[0]), &f.context(0, 50), &request)
            .is_err()
    );
    free.store(64 * 1024 * 1024 * 1024, std::sync::atomic::Ordering::SeqCst);
    submit(&f, &request);
}

/// The inbox reserve exists for inbox acceptance: an ordinary body is still accepted with
/// less free space than that reserve, while a record cannot use it, and bodies stop at the
/// smaller body floor.
#[test]
fn ordinary_bodies_use_the_inbox_reserve_but_leave_the_body_floor() {
    let free = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = std::sync::Arc::clone(&free);
    let f = Fixture::with_config(1, move |config| {
        config.capacity_probe = Some(std::sync::Arc::new(move |_| {
            Ok(probe.load(std::sync::atomic::Ordering::SeqCst))
        }));
    });
    let config = f.store.config();
    assert!(config.body_floor_bytes < config.inbox_reserve_bytes);
    let between =
        config.body_floor_bytes + (config.inbox_reserve_bytes - config.body_floor_bytes) / 2;
    free.store(between, std::sync::atomic::Ordering::SeqCst);
    submit(&f, &copy_request(&f, 72, Wake::NONE));
    let record = crate::records::fixtures::publication(
        &f,
        hub_core::mailbox::records::RecordKind::RECOVERY,
        1,
        1,
        None,
        &[vec![1; 49]],
    )
    .remove(0);
    assert!(matches!(
        f.store
            .commit_group(
                f.clock,
                &[crate::ReadyMutation {
                    context: f.context(0, 51),
                    actor: Some(f.actors[0].clone()),
                    request: crate::MutationRequest::Record(record),
                }],
            )
            .unwrap()
            .into_outcome()[0],
        Err(StoreError::Full)
    ));
    free.store(config.body_floor_bytes, std::sync::atomic::Ordering::SeqCst);
    let request = copy_request(&f, 73, Wake::NONE);
    assert!(
        f.store
            .put(f.clock, None, &f.context(0, 50), &request)
            .is_err_and(|error| error.code() == hub_core::mailbox::error::STORE_FULL),
        "a body at the floor was accepted or refused for another reason"
    );
}

#[test]
fn expiry_fence_survives_equality_and_unhealthy_clock_refuses_pruning() {
    let mut f = Fixture::new(1);
    let mut request = copy_request(&f, 41, Wake::NONE);
    let mut copy = request.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.not_after = f.clock.wall_ms + 1000;
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    request.copy = CanonicalBytes::from_value(&copy).unwrap();
    sign(&f, &mut request);
    submit(&f, &request);
    ack(&f, 0, 41, AckDisposition::STORED);
    let unhealthy = ClockSample {
        wall_ms: f.clock.wall_ms + 1_000_000,
        monotonic_ms: f.clock.monotonic_ms,
    };
    assert!(matches!(
        f.store.sweep_expired(unhealthy),
        Err(StoreError::Clock)
    ));
    f.clock.wall_ms += 301_000;
    f.clock.monotonic_ms += 301_000;
    let _ = f.store.sweep_expired(f.clock).unwrap();
    assert_eq!(status(&f, 41), StatusState::COMMITTED);
    f.clock.wall_ms += 1;
    f.clock.monotonic_ms += 1;
    let _ = f.store.sweep_expired(f.clock).unwrap();
    assert_eq!(status(&f, 41), StatusState::GONE);
}

/// MB-15: a hostile friend filling the plan used to evict the owner's copy
/// that one device had stored while a sibling device still had it pending.
#[test]
fn a_copy_a_sibling_still_needs_is_never_evicted() {
    let f = Fixture::new(2);
    submit(&f, &copy_request(&f, 81, Wake::NONE));
    ack(&f, 0, 81, AckDisposition::STORED);
    let evicted = f
        .store
        .write(f.clock, false, |tx, _| {
            let mut row = data::metadata(tx, CopyId::from_bytes([81; 32]))?.unwrap();
            assert!(row.holder_evidence);
            assert_ne!(row.pending_bitmap, 0, "the sibling still has it pending");
            data::release_copy_tx(tx, &mut row, data::Release::Evict { today: 0 })
        })
        .unwrap()
        .into_outcome();
    assert!(!evicted);
}

/// MBX-12: a copy one device holds and a lagging sibling still waits for used to block quota
/// eviction until that sibling came back. After a bounded wait the oldest held copy makes room;
/// before it, the sibling's pending copy still stays.
#[test]
fn quota_evicts_a_held_copy_a_lagging_sibling_waits_for_after_a_bounded_wait() {
    let mut f = Fixture::new(2);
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
    let mut update = stored.update.decode().unwrap();
    let mut grant: Grant = decode_canonical_body(update.payload.as_slice()).unwrap();
    grant.revision += 1;
    grant.max_items = 2;
    update.payload = BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap();
    let batch = GrantBatch {
        grants: BoundedVec::new(vec![
            CanonicalBytes::<GrantUpdate, 219>::from_value(&update).unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let _ = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 54), &batch, f.clock)
        .unwrap();
    submit(&f, &copy_request(&f, 21, Wake::NONE));
    submit(&f, &copy_request(&f, 22, Wake::NONE));
    // The phone stores both; the tablet is off.
    ack(&f, 0, 21, AckDisposition::STORED);
    ack(&f, 0, 22, AckDisposition::STORED);
    let next = copy_request(&f, 23, Wake::NONE);
    assert!(
        matches!(
            f.store.put(f.clock, None, &f.context(0, 50), &next),
            Err(StoreError::Quota)
        ),
        "within the wait the sibling's pending copies stay"
    );
    let wait = u64::from(crate::policy::HELD_SIBLING_WAIT_DAYS) * 86_400_000;
    f.clock.wall_ms += wait;
    f.clock.monotonic_ms += wait;
    let next = copy_request(&f, 23, Wake::NONE);
    submit(&f, &next);
    assert!(meta(&f, 21).is_none(), "the oldest held copy made room");
    assert!(meta(&f, 22).is_some());
    assert!(meta(&f, 23).is_some());
}
