//! Real transaction isolation and accepted-member ordering across a durable group.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{counters, data, schema, tables, test_support::Fixture};
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake, ciphertext_size},
        ids::CopyId,
        inbox::{AckDisposition, AckEntry},
        provisioning::Plan,
    },
    wire::Ed25519Signature,
};

pub(crate) fn put(fixture: &Fixture, id: u8, class: SizeClass) -> ReadyMutation {
    let context = fixture.context(0, id);
    let header = CopyHeader {
        copy_id: CopyId::from_bytes([id; 32]),
        grant_id: fixture.grant_id,
        epoch: fixture.roster.epoch,
        not_after: fixture.clock.wall_ms + 600_000,
        wake: Wake::NONE,
        size_class: class,
        ext: Default::default(),
    };
    let copy = Copy {
        header: CanonicalBytes::from_value(&header).unwrap(),
        enc: [5; 32],
        ciphertext: BoundedBytes::new(vec![id; ciphertext_size(class).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let mut request = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = fixture
        .writer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    ReadyMutation {
        context,
        actor: None,
        request: MutationRequest::Put(request),
    }
}

#[test]
fn refused_member_rolls_back_rates_and_reservations_without_losing_accepted_members() {
    let fixture = Fixture::with_plan(
        1,
        Plan {
            max_items: 1,
            ..Plan::DEFAULT_CERTIFICATE
        },
    );
    let ack = Ack {
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&AckEntry {
                copy_id: CopyId::from_bytes([11; 32]),
                disposition: AckDisposition::STORED,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let group = vec![
        put(&fixture, 11, SizeClass::KIB_1),
        put(&fixture, 12, SizeClass::KIB_1),
        ReadyMutation {
            context: fixture.context(0, 13),
            actor: Some(fixture.actors[0].clone()),
            request: MutationRequest::Ack(ack),
        },
        put(&fixture, 14, SizeClass::KIB_1),
    ];
    let results = fixture
        .store
        .commit_group(fixture.clock, &group)
        .unwrap()
        .into_outcome();
    assert!(matches!(&results[0], Ok(MutationReply::Put(_))));
    assert!(matches!(&results[1], Err(StoreError::Quota)));
    assert!(matches!(&results[2], Ok(MutationReply::Ack(_))));
    assert!(matches!(&results[3], Ok(MutationReply::Put(_))));
    fixture
        .store
        .read(|tx| {
            assert_eq!(counters::global(tx)?.terminal_entries, 2);
            assert_eq!(
                counters::allocation_usage(tx, fixture.allocation)?.resident_items,
                1
            );
            assert!(data::retained(
                tx,
                CopyId::from_bytes([11; 32]),
                fixture.clock.wall_ms
            )?);
            assert!(!data::retained(
                tx,
                CopyId::from_bytes([12; 32]),
                fixture.clock.wall_ms
            )?);
            assert!(tables::raw_get(tx, schema::COPY_BODIES, &[11; 32])?.is_none());
            assert!(tables::raw_get(tx, schema::COPY_BODIES, &[14; 32])?.is_some());
            Ok(())
        })
        .unwrap();
    let fixture = fixture.reopen();
    assert_eq!(
        fixture
            .store
            .read(|tx| Ok(counters::global(tx)?.terminal_entries))
            .unwrap(),
        2
    );
}

#[test]
fn exact_retry_in_group_sees_preceding_admission_without_charging_twice() {
    let fixture = Fixture::new(1);
    let mut retry = put(&fixture, 21, SizeClass::KIB_1);
    retry.context.request_id = [22; 16];
    if let MutationRequest::Put(body) = &mut retry.request {
        body.signature = fixture
            .writer
            .sign_command(
                &retry.context.exporter,
                &retry.context.request_id,
                FrameKind::PUT.code(),
                &body.unsigned_bytes().unwrap(),
            )
            .unwrap();
    }
    let group = [put(&fixture, 21, SizeClass::KIB_1), retry];
    let result = fixture
        .store
        .commit_group(fixture.clock, &group)
        .unwrap()
        .into_outcome();
    assert!(result.iter().all(Result::is_ok));
    assert_eq!(
        fixture
            .store
            .read(|tx| Ok(counters::global(tx)?.terminal_entries))
            .unwrap(),
        1
    );
}

#[test]
fn group_bounds_are_checked_before_any_admission() {
    let fixture = Fixture::new(1);
    let bytes = (31..35)
        .map(|id| put(&fixture, id, SizeClass::KIB_272))
        .collect::<Vec<_>>();
    assert!(matches!(
        fixture.store.commit_group(fixture.clock, &bytes),
        Err(StoreError::Malformed)
    ));
    let count = (40..73)
        .map(|id| put(&fixture, id, SizeClass::KIB_1))
        .collect::<Vec<_>>();
    assert!(matches!(
        fixture.store.commit_group(fixture.clock, &count),
        Err(StoreError::Malformed)
    ));
    assert!(matches!(
        fixture.store.commit_group(fixture.clock, &[]),
        Err(StoreError::Malformed)
    ));
    assert_eq!(
        fixture
            .store
            .read(|tx| Ok(counters::global(tx)?.terminal_entries))
            .unwrap(),
        0
    );
}

/// MS-3: one record page short of the protected reserve fails alone; the
/// message put in the same group still commits.
#[test]
fn a_protected_member_short_of_the_reserve_fails_alone() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    let available = Arc::new(AtomicU64::new(u64::MAX));
    let probe = Arc::clone(&available);
    let fixture = Fixture::with_config(1, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    let record = crate::records::fixtures::publication(
        &fixture,
        hub_core::mailbox::records::RecordKind::RECOVERY,
        1,
        1,
        None,
        &[vec![1; 49]],
    )
    .remove(0);
    available.store(
        fixture.store.config().inbox_reserve_bytes / 2,
        Ordering::SeqCst,
    );
    let group = vec![
        ReadyMutation {
            context: fixture.context(0, 20),
            actor: Some(fixture.actors[0].clone()),
            request: MutationRequest::Record(record),
        },
        put(&fixture, 21, SizeClass::KIB_1),
    ];
    let results = fixture
        .store
        .commit_group(fixture.clock, &group)
        .unwrap()
        .into_outcome();
    assert!(matches!(&results[0], Err(StoreError::Full)));
    assert!(matches!(&results[1], Ok(MutationReply::Put(_))));
    fixture
        .store
        .read(|tx| {
            assert!(tables::raw_get(tx, schema::COPY_BODIES, &[21; 32])?.is_some());
            Ok(())
        })
        .unwrap();
}
