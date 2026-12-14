//! Existing R5 envelopes remain slot-owned and separate call/message work coalesces.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
mod decision_tests;
use crate::{
    put::tests::{copy_request, submit},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    push::{
        PushGatewayKeyId, PushWakeClass, PushWakeResult, SEALED_PUSH_REGISTRATION_BODY_BYTES,
        SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES, SealedPushRegistration,
    },
    wire::WireVersion,
};

pub(super) fn registration(byte: u8) -> BoundedBytes<SEALED_PUSH_REGISTRATION_BODY_BYTES> {
    BoundedBytes::new(
        encode_canonical_body(&SealedPushRegistration {
            version: WireVersion::new(),
            gateway_key_id: PushGatewayKeyId([byte; 8]),
            hpke_enc: [byte; 32],
            ciphertext: BoundedBytes::new(vec![byte; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES])
                .unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    )
    .unwrap()
}
fn register(f: &Fixture, byte: u8) {
    let _ = f
        .store
        .push_set(
            f.clock,
            &f.actors[0],
            &f.context(0, 80),
            &PushSet {
                decision_version: u64::from(byte),
                registration: Some(registration(byte)),
                ext: Default::default(),
            },
        )
        .unwrap();
}
fn take(f: &Fixture) -> Vec<WakeDispatch> {
    let first = f.store.take_wakes(f.clock).unwrap().into_outcome();
    if first.is_empty() {
        f.store.take_wakes(f.clock).unwrap().into_outcome()
    } else {
        first
    }
}

#[test]
fn message_coalescing_does_not_delay_a_real_call_or_repeat_a_put() {
    let mut f = Fixture::new(2);
    register(&f, 1);
    let message = copy_request(&f, 81, Wake::MESSAGE);
    submit(&f, &message);
    submit(&f, &message);
    assert!(take(&f).is_empty());
    submit(&f, &copy_request(&f, 82, Wake::CALL));
    let calls = take(&f);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].wake().class, PushWakeClass::CALL);
    let _ = f
        .store
        .complete_wake(f.clock, &calls[0], PushWakeResult::SENT, 0)
        .unwrap();
    f.clock.wall_ms += 3000;
    f.clock.monotonic_ms += 3000;
    let messages = take(&f);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].wake().class, PushWakeClass::MESSAGE);
    let _ = f
        .store
        .complete_wake(f.clock, &messages[0], PushWakeResult::SENT, 0)
        .unwrap();
    assert!(take(&f).is_empty());
    submit(&f, &message);
    assert!(take(&f).is_empty());
}

#[test]
fn stale_invalid_token_reply_cannot_remove_a_rotated_registration() {
    let f = Fixture::new(1);
    register(&f, 1);
    submit(&f, &copy_request(&f, 83, Wake::CALL));
    let claims = take(&f);
    assert_eq!(claims.len(), 1);
    register(&f, 2);
    let _ = f
        .store
        .complete_wake(f.clock, &claims[0], PushWakeResult::GONE, 0)
        .unwrap();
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
        row.push_registration.unwrap().as_slice(),
        registration(2).as_slice()
    );
}

#[test]
fn provider_failure_has_bounded_retries_and_never_changes_custody() {
    let mut f = Fixture::new(1);
    register(&f, 1);
    submit(&f, &copy_request(&f, 84, Wake::CALL));
    let claims = take(&f);
    let deadline = claims[0].deadline();
    let _ = f
        .store
        .complete_wake(f.clock, &claims[0], PushWakeResult::RETRY, u32::MAX)
        .unwrap();
    f.clock.monotonic_ms += deadline - f.clock.wall_ms;
    f.clock.wall_ms = deadline;
    assert!(take(&f).is_empty());
    assert!(crate::put::tests::meta(&f, 84).is_some());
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
    assert!(row.push_registration.is_some());
}

/// Push review: a provider 429 used to drop the pending wake unless the slot was dirtied again.
#[test]
fn a_provider_rate_limit_keeps_the_wake_for_a_later_try() {
    let mut f = Fixture::new(1);
    register(&f, 1);
    submit(&f, &copy_request(&f, 86, Wake::CALL));
    let claims = take(&f);
    assert_eq!(claims.len(), 1);
    let _ = f
        .store
        .complete_wake(f.clock, &claims[0], PushWakeResult::RATE_LIMITED, 5_000)
        .unwrap();
    f.clock.monotonic_ms += 60_000;
    f.clock.wall_ms += 60_000;
    assert_eq!(take(&f).len(), 1, "the wake is tried again");
}

#[test]
fn unknown_optional_r5_registration_never_blocks_the_inbox_or_produces_a_wake() {
    use hub_core::mailbox::inbox::Pending;
    let mut f = Fixture::new(1);
    register(&f, 1);
    // First create eligible dirty work, then simulate a newer writer's canonical token.
    submit(&f, &copy_request(&f, 85, Wake::CALL));
    let mut future = registration(1).into_inner();
    future.extend_from_slice(&[3, 3, 1, 9]);
    f.store
        .write(f.clock, false, |tx, _| {
            let key = schema::slot_key(f.allocation, f.slots[0]);
            let mut slot: SlotRecord = tables::get(tx, schema::SLOTS, &key)?.unwrap();
            slot.push_registration = Some(BoundedBytes::new(future.clone()).unwrap());
            tables::put(tx, schema::SLOTS, &key, &slot)
        })
        .unwrap()
        .into_outcome();
    assert!(take(&f).is_empty());
    let pending = f
        .store
        .pending(
            f.clock,
            &f.actors[0],
            &f.context(0, 86),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(pending.items.len(), 1);
    submit(&f, &copy_request(&f, 86, Wake::MESSAGE));
    f.clock.wall_ms += 3000;
    f.clock.monotonic_ms += 3000;
    assert!(take(&f).is_empty());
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
    assert_eq!(slot.push_registration.unwrap().as_slice(), future);
}

#[test]
fn an_inflight_success_preserves_fresh_dirtiness_without_renewing_its_horizon() {
    let mut f = Fixture::new(1);
    register(&f, 1);
    let first = copy_request(&f, 87, Wake::CALL);
    submit(&f, &first);
    let claim = take(&f).pop().unwrap();
    let deadline = claim.deadline();
    f.clock.wall_ms += 1_000;
    f.clock.monotonic_ms += 1_000;
    submit(&f, &copy_request(&f, 88, Wake::CALL));
    f.store
        .complete_wake(f.clock, &claim, PushWakeResult::SENT, 0)
        .unwrap()
        .into_outcome();
    let newer = take(&f).pop().unwrap();
    assert_eq!(newer.deadline(), deadline);
    // Exact retry does not introduce another dirty generation.
    submit(&f, &first);
    f.store
        .complete_wake(f.clock, &newer, PushWakeResult::SENT, 0)
        .unwrap()
        .into_outcome();
    assert!(take(&f).is_empty());
}

#[test]
fn a_maximal_sealed_registration_round_trips_and_is_stored_in_the_slot() {
    use hub_core::{
        codec::{CanonicalBody, decode_canonical_body},
        limits::SMALL_EXTENSION_BYTES,
    };
    let sealed = SealedPushRegistration {
        version: WireVersion::new(),
        gateway_key_id: PushGatewayKeyId([7; 8]),
        hpke_enc: [8; 32],
        ciphertext: BoundedBytes::new(vec![9; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES]).unwrap(),
        ext: Default::default(),
    };
    let registration = encode_canonical_body(&sealed).unwrap();
    assert_eq!(
        registration.len(),
        SEALED_PUSH_REGISTRATION_BODY_BYTES - 2 - SMALL_EXTENSION_BYTES
    );

    let request = PushSet {
        decision_version: u64::MAX,
        registration: Some(BoundedBytes::new(registration.clone()).unwrap()),
        ext: Default::default(),
    };
    let wire = encode_canonical_body(&request).unwrap();
    assert_eq!(
        wire.len(),
        PushSet::MAX_BODY_BYTES - 2 - SMALL_EXTENSION_BYTES - 32
    );
    let decoded: PushSet = decode_canonical_body(&wire).unwrap();
    assert_eq!(
        decoded.registration.as_ref().unwrap().as_slice(),
        registration.as_slice()
    );

    let f = Fixture::new(1);
    let _ = f
        .store
        .push_set(f.clock, &f.actors[0], &f.context(0, 89), &decoded)
        .unwrap();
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
        row.push_registration.as_ref().unwrap().as_slice(),
        registration.as_slice()
    );
}

/// SRV-09: one wake row that does not decode, placed before a real call
/// wake, no longer fails every batch on the store: the bad row is dropped and
/// the call is still sent.
#[test]
fn a_corrupt_wake_row_is_dropped_and_never_blocks_other_wakes() {
    let f = Fixture::new(2);
    register(&f, 1);
    submit(&f, &copy_request(&f, 82, Wake::CALL));
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::PENDING_WAKES, &[0], &[0xff, 0xfe, 0xfd])
        })
        .unwrap()
        .into_outcome();
    let calls = take(&f);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].wake().class, PushWakeClass::CALL);
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::PENDING_WAKES, &[0]))
            .unwrap()
            .is_none(),
        "the corrupt row is gone"
    );
}

/// MB-16: a device's own hourly wake budget holds across every sender: once
/// it and the sender's first-wake allowance are spent, further copies still
/// arrive but no longer ring the device.
#[test]
fn a_device_wake_budget_holds_across_senders() {
    let f = Fixture::new(1);
    register(&f, 1);
    let device = crate::quota::Scope::Own(f.allocation, f.slots[0]);
    f.store
        .write(f.clock, false, |tx, now| {
            let first = [&[9_u8][..], &device.key(), &f.grant_id.into_bytes()].concat();
            assert!(crate::rate::take_key(
                tx,
                first,
                crate::rate::Limit {
                    category: 9,
                    window_ms: 10 * 60_000,
                    items: 1,
                    bytes: u64::MAX,
                },
                now,
                0,
            )?);
            for _ in 0..DEVICE_CALL_WAKES_PER_HOUR {
                assert!(crate::rate::take(
                    tx,
                    device,
                    crate::rate::Limit {
                        category: 8,
                        window_ms: 3_600_000,
                        items: DEVICE_CALL_WAKES_PER_HOUR,
                        bytes: u64::MAX,
                    },
                    now,
                    0,
                )?);
            }
            Ok(())
        })
        .unwrap()
        .into_outcome();
    submit(&f, &copy_request(&f, 83, Wake::CALL));
    assert!(
        take(&f).is_empty(),
        "the device is not rung past its budget"
    );
}

/// Review round 3: one friend spamming calls used to drain the device's
/// whole call budget and silence every other friend. Each sender has a small
/// slice, and its first wake in a window always rings.
#[test]
fn one_spamming_friend_cannot_silence_another_friends_call() {
    let f = Fixture::new(1);
    register(&f, 1);
    let rung = |f: &Fixture| {
        f.store
            .read(|tx| {
                Ok(tables::get::<WakeRow>(
                    tx,
                    schema::PENDING_WAKES,
                    &key(f.allocation, f.slots[0], Wake::CALL),
                )?
                .map_or(0, |row| row.dirty_generation))
            })
            .unwrap()
    };
    for id in 0..10_u8 {
        submit(&f, &copy_request(&f, id, Wake::CALL));
    }
    let after_ten = rung(&f);
    for id in 10..100_u8 {
        submit(&f, &copy_request(&f, id, Wake::CALL));
    }
    assert_eq!(
        rung(&f),
        after_ten,
        "the spamming friend is held to its slice"
    );
    let second = f.add_grant(78, 90);
    submit(
        &f,
        &crate::put::tests::copy_request_via(&f, 200, Wake::CALL, second),
    );
    assert!(rung(&f) > after_ten, "the second friend's call rings");
}

/// Hostile audit of land/c2: stranger request copies (`PoolKind` other than
/// ordinary) ring a device only from a small hourly budget of their own, so
/// 30 strangers sending 200 waking requests an hour never spend the device's
/// shared message budget: a friend's next message still wakes it.
#[test]
fn strangers_never_spend_the_device_message_wake_budget() {
    use hub_core::{
        bounded::BoundedBytes,
        codec::CanonicalBytes,
        mailbox::{
            copy::{Copy, CopyHeader, SizeClass},
            ids::{CopyId, GrantId},
            storage_types::data_rows::{CopyMetaRow, PoolKind},
        },
    };
    let f = Fixture::new(1);
    register(&f, 1);
    let rung = |f: &Fixture| {
        f.store
            .read(|tx| {
                Ok(tables::get::<WakeRow>(
                    tx,
                    schema::PENDING_WAKES,
                    &key(f.allocation, f.slots[0], Wake::MESSAGE),
                )?
                .map_or(0, |row| row.dirty_generation))
            })
            .unwrap()
    };
    let copy = Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([0xa7; 32]),
            grant_id: GrantId::from_bytes([9; 16]),
            epoch: 1,
            not_after: f.clock.wall_ms + 3_600_000,
            wake: Wake::MESSAGE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [3; 32],
        ciphertext: BoundedBytes::new(vec![7; 4096]).unwrap(),
        ext: Default::default(),
    };
    let frozen = CanonicalBytes::<Copy, 278_762>::from_value(&copy).unwrap();
    f.store
        .write(f.clock, true, |tx, now| {
            let plan = f.roster.plan.decode().unwrap();
            f.store
                .admit_copy_tx(
                    tx,
                    &frozen,
                    crate::put::Placement {
                        allocation: f.allocation,
                        plan: &plan,
                        epoch: 1,
                        author_slot: None,
                        grant: None,
                        pool: PoolKind::PUBLIC,
                        sender: Some([1; 32]),
                        writer: None,
                    },
                    now,
                )
                .map(|_| ())
        })
        .unwrap()
        .into_outcome();
    // The other 199 requests of the hour, from 30 strangers, mark the device
    // as their copies would.
    f.store
        .write(f.clock, false, |tx, now| {
            // The stranger's copy admitted above is stored.
            let mut row = tables::get::<CopyMetaRow>(tx, schema::COPY_META, &[0xa7; 32])?.unwrap();
            let slots = f.store.active_slots(tx, f.allocation)?;
            for request in 1..200_u8 {
                row.ext.sender = Some([request % 30; 32]);
                mark_copy_tx(tx, &row, &slots, None, now)?;
            }
            Ok(())
        })
        .unwrap()
        .into_outcome();
    submit(&f, &copy_request(&f, 1, Wake::MESSAGE));
    let first = rung(&f);
    submit(&f, &copy_request(&f, 2, Wake::MESSAGE));
    assert!(
        rung(&f) > first,
        "the friend's next message still wakes the device"
    );
}

/// Review 2026-11-30: per-sender wake rows are keyed by device, so a revoked
/// friend's rows stayed behind. Revoking the grant now removes them.
#[test]
fn revoking_a_grant_removes_its_per_sender_wake_rows() {
    let f = Fixture::new(1);
    register(&f, 1);
    let friend = f.add_grant(78, 90);
    submit(
        &f,
        &crate::put::tests::copy_request_via(&f, 1, Wake::CALL, friend),
    );
    let rows = |f: &Fixture| {
        f.store
            .read(|tx| {
                let mut found = 0;
                for category in [9, 10, 11] {
                    let key = crate::wake::sender_key(category, f.allocation, f.slots[0], friend);
                    found += usize::from(tables::raw_get(tx, schema::RATES, &key)?.is_some());
                }
                Ok(found)
            })
            .unwrap()
    };
    assert_eq!(rows(&f), 2, "the first-wake row and the call slice");
    f.set_grant(78, 91, 2, hub_core::mailbox::grants::GrantState::REVOKED);
    assert_eq!(rows(&f), 0, "the revoked friend leaves no wake rows");
}

/// MBX-08: the gateway answers RETRY for a token inside its spacing
/// (`hub-push-gateway` server.rs). The mailbox backs such a wake off
/// exponentially, so one wake is not offered (and billed) every second until
/// its deadline.
#[test]
fn a_coalesced_wake_backs_off_instead_of_retrying_every_second() {
    let mut f = Fixture::new(1);
    register(&f, 1);
    submit(&f, &copy_request(&f, 85, Wake::CALL));
    let start = f.clock.wall_ms;
    let mut offers = 0;
    while f.clock.wall_ms < start + crate::policy::WAKE_DEADLINE_MS {
        for claim in take(&f) {
            offers += 1;
            let _ = f
                .store
                .complete_wake(f.clock, &claim, PushWakeResult::RETRY, 0)
                .unwrap();
        }
        f.clock.wall_ms += 1_000;
        f.clock.monotonic_ms += 1_000;
    }
    assert!(
        (2..=8).contains(&offers),
        "one wake was offered to the gateway {offers} times in two minutes"
    );
}
