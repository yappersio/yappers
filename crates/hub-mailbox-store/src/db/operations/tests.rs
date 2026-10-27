//! Explicit restore keeps admission floors; clock correction survives a normal restart.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{control::tests::signed_mutation, test_support::Fixture};
use hub_core::mailbox_next::{ops::FrameKind, replies::ControlState};
use std::{io, sync::Arc};

#[test]
fn restored_old_message_image_rotates_incarnation_and_keeps_the_new_ledger_fence() {
    let mut f = Fixture::new(1);
    let message = f.message_path();
    let ledger = f.ledger_path();
    let backup = f.dir.path().join("old-message.redb");
    let config = f.store.config.clone();
    let old_incarnation = f.store.incarnation();
    drop(f.store);
    std::fs::copy(&message, &backup).unwrap();
    f.store = Store::open(&message, &ledger, config.clone(), f.clock, [19; 16]).unwrap();
    let mut roster = f.roster.clone();
    roster.revision += 1;
    let request = signed_mutation(&f, roster, 0, FrameKind::SLOT_SET);
    f.store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    drop(f.store);
    std::fs::copy(&backup, &message).unwrap();
    f.store = Store::open_restored(&message, &ledger, config, f.clock, [29; 16]).unwrap();
    assert_ne!(f.store.incarnation(), old_incarnation);
    assert_eq!(f.store.incarnation().0, [29; 16]);
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Rebuild)
    ));
    let marker: RestoreMarker = f
        .store
        .read(|tx| tables::get(tx, schema::META, RESTORED)?.ok_or(StoreError::Integrity))
        .unwrap();
    assert_eq!(marker.old_incarnation, old_incarnation.0);
    assert_eq!(marker.new_incarnation, [29; 16]);
    assert_eq!(marker.restored_at_ms, f.clock.wall_ms);
    assert_eq!(
        f.store
            .slot_set(&f.context(0, 30), &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    let f = f.reopen();
    assert_eq!(f.store.incarnation().0, [29; 16]);
}

#[test]
fn restored_open_requires_existing_images_and_a_different_incarnation() {
    let f = Fixture::new(1);
    let config = f.store.config.clone();
    let message = f.message_path();
    let ledger = f.ledger_path();
    let clock = f.clock;
    let incarnation = f.store.incarnation().0;
    drop(f.store);
    assert!(matches!(
        Store::open_restored(&message, &ledger, config.clone(), clock, incarnation),
        Err(StoreError::Malformed)
    ));
    assert!(
        Store::open_restored(
            f.dir.path().join("absent.redb"),
            &ledger,
            config,
            clock,
            [29; 16]
        )
        .is_err()
    );
    assert!(!f.dir.path().join("absent.redb").exists());
}

fn persisted_future_floor(mut f: Fixture) -> Fixture {
    let future = f.clock.wall_ms + 365 * 86_400_000;
    corrected_floor(&f.store.db, future, f.clock.wall_ms).unwrap();
    corrected_floor(&f.store.ledger, future, f.clock.wall_ms).unwrap();
    let config = f.store.config.clone();
    let message = f.message_path();
    let ledger = f.ledger_path();
    drop(f.store);
    f.store = Store::open(message, ledger, config, f.clock, [19; 16]).unwrap();
    f
}

#[test]
fn operator_correction_recovers_a_persisted_future_floor_and_survives_restart() {
    let f = persisted_future_floor(Fixture::new(1));
    assert!(f.store.clock_health(f.clock).unwrap().admission_frozen);
    assert!(matches!(
        f.store.time(f.clock, true),
        Err(StoreError::Clock)
    ));
    let health = f
        .store
        .acknowledge_clock_correction(f.clock)
        .unwrap()
        .into_outcome();
    assert!(!health.admission_frozen);
    assert_eq!(health.floor_ms, f.clock.wall_ms);
    assert_eq!(f.store.time(f.clock, true).unwrap(), f.clock.wall_ms);
    let f = f.reopen();
    assert!(!f.store.clock_health(f.clock).unwrap().admission_frozen);
    for database in [&f.store.db, &f.store.ledger] {
        let read = database.begin_read().unwrap();
        assert_eq!(load_floor(&read).unwrap(), f.clock.wall_ms);
        let marker: ClockCorrection = tables::get(&read, schema::META, CLOCK_CORRECTION)
            .unwrap()
            .unwrap();
        assert_eq!(marker.old_floor_ms, f.clock.wall_ms + 365 * 86_400_000);
        assert_eq!(marker.new_floor_ms, f.clock.wall_ms);
    }
}

#[test]
fn interrupted_clock_correction_remains_frozen_until_explicit_retry() {
    let mut f = persisted_future_floor(Fixture::new(1));
    f.store.test_hook = Some(Arc::new(|point| {
        if point == crate::test_hooks::CommitPoint::BeforeMessage {
            return Err(io::Error::other("interrupted clock correction"));
        }
        Ok(())
    }));
    assert!(f.store.acknowledge_clock_correction(f.clock).is_err());
    assert!(f.store.clock_health(f.clock).unwrap().admission_frozen);
    let f = f.reopen();
    assert!(f.store.clock_health(f.clock).unwrap().admission_frozen);
    f.store
        .acknowledge_clock_correction(f.clock)
        .unwrap()
        .into_outcome();
    assert!(!f.store.clock_health(f.clock).unwrap().admission_frozen);
}

#[test]
fn operator_marker_updates_preserve_existing_ignorable_extensions() {
    let mut f = persisted_future_floor(Fixture::new(1));
    for database in [&f.store.db, &f.store.ledger] {
        let tx = WriteTransaction::new(database.begin_write().unwrap()).unwrap();
        let mut bytes = tables::raw_get(&tx, schema::META, CLOCK_CORRECTION)
            .unwrap()
            .unwrap();
        bytes.extend_from_slice(&[3, 2, 1, 9]);
        tables::raw_put(&tx, schema::META, CLOCK_CORRECTION, &bytes).unwrap();
        tx.commit().unwrap();
    }
    f.store
        .acknowledge_clock_correction(f.clock)
        .unwrap()
        .into_outcome();
    for database in [&f.store.db, &f.store.ledger] {
        let bytes = tables::raw_get(
            &database.begin_read().unwrap(),
            schema::META,
            CLOCK_CORRECTION,
        )
        .unwrap()
        .unwrap();
        assert!(bytes.ends_with(&[3, 2, 1, 9]));
        let marker: ClockCorrection = decode_canonical_body(&bytes).unwrap();
        assert_eq!(marker.new_floor_ms, f.clock.wall_ms);
    }
    f.store
        .write(f.clock, false, |tx, _| {
            let marker = RestoreMarker {
                old_incarnation: [1; 16],
                new_incarnation: f.store.incarnation.0,
                restored_at_ms: f.clock.wall_ms,
                ext: Default::default(),
            };
            let mut bytes = encode_canonical_body(&marker)?;
            bytes.extend_from_slice(&[3, 2, 1, 9]);
            tables::raw_put(tx, schema::META, RESTORED, &bytes)
        })
        .unwrap()
        .into_outcome();
    let config = f.store.config.clone();
    let message = f.message_path();
    let ledger = f.ledger_path();
    drop(f.store);
    f.store = Store::open_restored(message, ledger, config, f.clock, [39; 16]).unwrap();
    let bytes = f
        .store
        .read(|tx| tables::raw_get(tx, schema::META, RESTORED))
        .unwrap()
        .unwrap();
    assert!(bytes.ends_with(&[3, 2, 1, 9]));
    let marker: RestoreMarker = decode_canonical_body(&bytes).unwrap();
    assert_eq!(marker.new_incarnation, [39; 16]);
}
