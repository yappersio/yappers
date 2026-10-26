//! Current-format startup, lost-image replay and stopped byte-preserving compaction.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{Store, StoreError, counters, schema, tables, test_support::Fixture};
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError, encode_canonical_body},
    mailbox_next::{ops::FrameKind, provisioning::Plan, requests::ControlMutation},
    wire::Ed25519Signature,
};

#[test]
fn ordinary_restart_keeps_identity_and_stopped_compaction_keeps_future_bytes() {
    let mut fixture = Fixture::in_directory(tempfile::TempDir::new().unwrap(), 1);
    fixture.set_plan(Plan::DEFAULT_CERTIFICATE);
    let incarnation = fixture.store.incarnation();
    let exact = fixture
        .store
        .write(fixture.clock, false, |tx, _| {
            let usage = counters::global(tx)?;
            let mut bytes = encode_canonical_body(&usage)?;
            bytes.extend_from_slice(&[3, 2, 1, 9]);
            tables::raw_put(tx, schema::META, b"usage", &bytes)?;
            Ok(bytes)
        })
        .unwrap()
        .into_outcome();
    let fixture = fixture.reopen();
    assert_eq!(fixture.store.incarnation(), incarnation);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let report = fixture
        .store
        .compact_stopped(fixture.dir.path().join("backup"))
        .unwrap();
    assert_ne!(report.verified_digest, [0; 32]);
    assert!(report.message_after <= report.message_before);
    assert!(report.ledger_after <= report.ledger_before);
    let store = Store::open(message, ledger, config, fixture.clock, [99; 16]).unwrap();
    assert_eq!(store.incarnation(), incarnation);
    assert_eq!(
        store
            .read(|tx| tables::raw_get(tx, schema::META, b"usage"))
            .unwrap()
            .unwrap(),
        exact
    );
}

#[test]
fn unknown_critical_current_row_does_not_select_a_fresh_start() {
    let fixture = Fixture::new(1);
    let incarnation = fixture.store.incarnation();
    fixture
        .store
        .write(fixture.clock, false, |tx, _| {
            let mut bytes = encode_canonical_body(&counters::global(tx)?)?;
            bytes.extend_from_slice(&[3, 3, 1, 9]);
            tables::raw_put(tx, schema::META, b"usage", &bytes)
        })
        .unwrap()
        .into_outcome();
    let fixture = fixture.reopen();
    assert_eq!(fixture.store.incarnation(), incarnation);
    assert!(matches!(
        fixture.store.read(counters::global),
        Err(StoreError::Canonical(CanonicalWireError::Unknown(_)))
    ));
}

#[test]
fn unsupported_marker_and_missing_ledger_are_refused_without_replacing_message_data() {
    for missing_ledger in [false, true] {
        let fixture = Fixture::new(1);
        if !missing_ledger {
            fixture
                .store
                .write(fixture.clock, false, |tx, _| {
                    tables::raw_put(tx, schema::META, b"format", &999_u32.to_be_bytes())
                })
                .unwrap()
                .into_outcome();
        }
        let message = fixture.message_path();
        let ledger = fixture.ledger_path();
        let config = fixture.store.config().clone();
        let bytes = std::fs::metadata(&message).unwrap().len();
        drop(fixture.store);
        if missing_ledger {
            std::fs::rename(&ledger, fixture.dir.path().join("saved-ledger.redb")).unwrap();
        }
        let opened = Store::open(&message, &ledger, config, fixture.clock, [99; 16]);
        if missing_ledger {
            assert!(matches!(opened, Err(StoreError::LedgerMissing)));
        } else {
            assert!(matches!(opened, Err(StoreError::Format)));
        }
        assert_eq!(std::fs::metadata(message).unwrap().len(), bytes);
    }
}

#[test]
fn loss_of_message_image_replays_existing_signed_control_without_root_resigning() {
    let mut fixture = Fixture::new(2);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let incarnation = fixture.store.incarnation();
    drop(fixture.store);
    std::fs::rename(&message, fixture.dir.path().join("lost-message-image.redb")).unwrap();
    fixture.store = Store::open(message, ledger, config, fixture.clock, [88; 16]).unwrap();
    assert_ne!(fixture.store.incarnation(), incarnation);
    let context = fixture.context(0, 9);
    let mut restore = ControlMutation {
        roster: CanonicalBytes::from_value(&fixture.roster).unwrap(),
        actor_slot: fixture.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    restore.signature = fixture.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &restore.unsigned_bytes().unwrap(),
        )
        .unwrap();
    fixture
        .store
        .allocate(&context, &restore, fixture.clock)
        .unwrap()
        .into_outcome();
    let installed = fixture
        .store
        .read(|tx| fixture.store.current_allocation(tx, fixture.allocation))
        .unwrap();
    assert_eq!(installed.roster.as_bytes(), restore.roster.as_bytes());
    assert_eq!(
        fixture
            .store
            .read(|tx| Ok(counters::global(tx)?.terminal_entries))
            .unwrap(),
        0
    );
}
