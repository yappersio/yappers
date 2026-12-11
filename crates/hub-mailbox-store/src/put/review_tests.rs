//! Allocation isolation, exact immutable bytes and own-history accounting.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    put::tests::{ack, copy_request, meta, sign, submit},
    test_support::Fixture,
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        ids::{AllocationId, CopyId, GrantId},
        inbox::AckDisposition,
    },
    wire::Ed25519Signature,
};

#[test]
fn live_foreign_copy_id_never_claims_commit_for_put_or_status() {
    let f = Fixture::new(2);
    let request = copy_request(&f, 75, Wake::NONE);
    submit(&f, &request);
    let mut foreign = meta(&f, 75).unwrap();
    foreign.allocation = AllocationId::from_bytes([0xA5; 32]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::put(tx, schema::COPY_META, &[75; 32], &foreign)
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &request),
        Err(StoreError::RetryLater)
    ));
    let context = f.context(0, 52);
    let mut status = Status {
        grant_id: f.grant_id,
        ids: BoundedVec::new(vec![CopyId::from_bytes([75; 32])]).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    status.signature = f
        .writer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::STATUS.code(),
            &status.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(
        f.store
            .status(f.clock, None, &context, &status)
            .unwrap()
            .states
            .as_slice(),
        &[StatusState::GONE]
    );
    assert_eq!(meta(&f, 75).unwrap().allocation, foreign.allocation);
}

#[test]
fn exact_copy_extensions_survive_and_future_deadline_is_malformed() {
    let f = Fixture::new(2);
    let mut request = copy_request(&f, 76, Wake::NONE);
    let mut frozen = request.copy.as_bytes().to_vec();
    frozen.extend_from_slice(&[5, 2, 3, 5, 6, 7]);
    request.copy = CanonicalBytes::from_bytes(frozen).unwrap();
    sign(&f, &mut request);
    submit(&f, &request);
    assert_eq!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::COPY_BODIES, &[76; 32]))
            .unwrap()
            .unwrap(),
        request.copy.as_bytes()
    );
    let mut invalid = copy_request(&f, 77, Wake::NONE);
    let mut copy = invalid.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.not_after = f.clock.wall_ms + 31 * 86_400_000;
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    invalid.copy = CanonicalBytes::from_value(&copy).unwrap();
    sign(&f, &mut invalid);
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &invalid),
        Err(StoreError::Malformed)
    ));
    assert!(meta(&f, 77).is_none());
}

#[test]
fn own_history_has_allocation_residence_and_only_per_slot_rate_rows() {
    let f = Fixture::new(3);
    let mut request = copy_request(&f, 78, Wake::NONE);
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
    f.store
        .put(f.clock, Some(&f.actors[0]), &context, &request)
        .unwrap()
        .into_outcome();
    ack(&f, 1, 78, AckDisposition::STORED);
    let row = meta(&f, 78).unwrap();
    assert!(row.holder_evidence);
    f.store
        .read(|tx| {
            let own = Scope::Own(f.allocation, f.slots[0]).key();
            assert!(tables::raw_get(tx, schema::USAGE, &own)?.is_none());
            assert!(tables::scan_prefix(tx, schema::EVICTABLE, &own, None, 1, 1024)?.is_empty());
            assert_eq!(
                counters::allocation_usage(tx, f.allocation)?.resident_items,
                1
            );
            assert!(
                tables::raw_get(
                    tx,
                    schema::EVICTABLE,
                    &data::evict_key(Scope::Allocation(f.allocation), &row)?
                )?
                .is_some()
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn foreign_namespace_never_observes_final_ack_eviction_restart_or_expiry() {
    for evict in [false, true] {
        let f = Fixture::new(if evict { 2 } else { 1 });
        let id = CopyId::from_bytes([91; 32]);
        let foreign = AllocationId::from_bytes([0xa5; 32]);
        let request = copy_request(&f, 91, Wake::NONE);
        submit(&f, &request);
        let query = |f: &Fixture, allocation| {
            f.store
                .read(|tx| data::retained_for(tx, id, allocation, f.clock.wall_ms))
                .unwrap()
        };
        assert!(!query(&f, foreign));
        assert!(query(&f, f.allocation));
        let collision = |f: &Fixture| {
            f.store.write(f.clock, false, |tx, now| {
                f.store.admit_copy_tx(
                    tx,
                    &request.copy,
                    Placement {
                        allocation: foreign,
                        plan: &Plan::DEFAULT_CERTIFICATE,
                        epoch: 1,
                        author_slot: None,
                        grant: None,
                        pool: PoolKind::ORDINARY,
                        sender: None,
                        writer: None,
                    },
                    now,
                )
            })
        };
        assert!(matches!(collision(&f), Err(StoreError::RetryLater)));
        ack(&f, 0, 91, AckDisposition::STORED);
        if evict {
            assert!(meta(&f, 91).unwrap().holder_evidence);
            // MB-15: quota eviction leaves a copy a sibling still has pending.
            assert!(matches!(
                f.store.write(f.clock, false, |tx, _| {
                    crate::eviction::ensure(
                        tx,
                        Scope::Allocation(f.allocation),
                        1,
                        u64::MAX,
                        4096,
                        0,
                        &mut crate::eviction::Budget::new(),
                    )
                }),
                Err(StoreError::Quota)
            ));
            ack(&f, 1, 91, AckDisposition::STORED);
        }
        assert!(meta(&f, 91).is_none());
        let mut f = f.reopen();
        assert!(matches!(collision(&f), Err(StoreError::RetryLater)));
        assert!(!query(&f, foreign));
        assert!(query(&f, f.allocation));
        assert!(matches!(
            f.store
                .read(|tx| Ok(data::tombstone(tx, id)?.unwrap().0.len()))
                .unwrap(),
            64
        ));
        // No terminal timing oracle through PUT's global collision fence either.
        f.store
            .read(|tx| {
                assert!(data::retained(tx, id, f.clock.wall_ms)?);
                Ok(())
            })
            .unwrap();
        let not_after = request
            .copy
            .decode()
            .unwrap()
            .header
            .decode()
            .unwrap()
            .not_after;
        let advance = data::fence(not_after).unwrap() + 1 - f.clock.wall_ms;
        f.clock.wall_ms += advance;
        f.clock.monotonic_ms += advance;
        assert!(!query(&f, foreign));
        assert!(!query(&f, f.allocation));
        f.store.sweep_expired(f.clock).unwrap().into_outcome();
        assert!(
            f.store
                .read(|tx| data::tombstone(tx, id))
                .unwrap()
                .is_none()
        );
        assert!(!query(&f, foreign));
    }
}
