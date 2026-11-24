//! Release-format startup and ladder, lost-image replay and stopped byte-preserving compaction.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{
    Store, StoreError, counters, db::CURRENT_FORMAT, schema, tables, test_support::Fixture,
};
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError, encode_canonical_body},
    mailbox::{
        copy::Wake, inbox::AckDisposition, ops::FrameKind, provisioning::Plan,
        requests::ControlMutation, storage_types::counters::GlobalUsage,
    },
    wire::Ed25519Signature,
};
use redb::ReadableDatabase;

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
fn newer_marker_and_missing_ledger_are_refused_without_replacing_message_data() {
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
        drop(fixture.store);
        // A valid redb close can trim allocator pages; preservation begins at
        // the completed close, before the attempted unsupported reopen.
        let closed = std::fs::read(&message).unwrap();
        if missing_ledger {
            std::fs::rename(&ledger, fixture.dir.path().join("saved-ledger.redb")).unwrap();
        }
        let opened = Store::open(&message, &ledger, config, fixture.clock, [99; 16]);
        if missing_ledger {
            assert!(matches!(opened, Err(StoreError::LedgerMissing)));
        } else {
            let error = opened.err().unwrap();
            assert!(matches!(
                error,
                StoreError::NewerFormat {
                    found: 999,
                    current: CURRENT_FORMAT
                }
            ));
            assert!(
                error
                    .to_string()
                    .contains("newer than this server supports")
            );
        }
        assert!(
            std::fs::read(&message).unwrap() == closed,
            "refused startup changed the closed message image"
        );
        if missing_ledger {
            assert!(
                !ledger.exists(),
                "refusal must not create an empty replacement ledger"
            );
        }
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

#[test]
fn fresh_absent_zero_length_and_empty_redb_images_can_initialize() {
    for state in 0..3 {
        let fixture = Fixture::new(1);
        let config = fixture.store.config().clone();
        let clock = fixture.clock;
        let directory = tempfile::tempdir().unwrap();
        let message = directory.path().join("messages.redb");
        let ledger = directory.path().join("ledger.redb");
        if state == 1 {
            std::fs::write(&message, []).unwrap();
            std::fs::write(&ledger, []).unwrap();
        } else if state == 2 {
            drop(redb::Database::create(&message).unwrap());
            drop(redb::Database::create(&ledger).unwrap());
        }
        let store = Store::open(&message, &ledger, config.clone(), clock, [89; 16]).unwrap();
        assert_eq!(store.incarnation().as_bytes(), &[89; 16]);
        assert_eq!(
            store
                .read(|tx| Ok(counters::global(tx)?.allocations))
                .unwrap(),
            0
        );
        assert_eq!(store.statistics().unwrap().resident_bytes, 0);
        drop(store);
        let reopened = Store::open(&message, &ledger, config, clock, [90; 16]).unwrap();
        assert_eq!(reopened.incarnation().as_bytes(), &[89; 16]);
    }
}

fn set_format(path: &std::path::Path, format: u32) {
    let db = redb::Database::create(path).unwrap();
    let tx = db.begin_write().unwrap();
    {
        let mut meta = tx.open_table(schema::META).unwrap();
        let bytes = format.to_be_bytes();
        meta.insert(b"format".as_slice(), bytes.as_slice()).unwrap();
    }
    tx.commit().unwrap();
}

#[derive(serde::Serialize)]
struct LegacyUsageV1 {
    terminal_entries: u64,
    terminal_bytes: u64,
    record_bytes: u64,
    record_steady_bytes: u64,
    control_bytes: u64,
    allocations: u32,
}

fn set_legacy_usage(path: &std::path::Path, usage: &GlobalUsage) {
    let bytes = postcard::to_allocvec(&LegacyUsageV1 {
        terminal_entries: usage.terminal_entries,
        terminal_bytes: usage.terminal_bytes,
        record_bytes: usage.record_bytes,
        record_steady_bytes: usage.record_steady_bytes,
        control_bytes: usage.control_bytes,
        allocations: usage.allocations,
    })
    .unwrap();
    let db = redb::Database::create(path).unwrap();
    let tx = db.begin_write().unwrap();
    {
        let mut meta = tx.open_table(schema::META).unwrap();
        meta.insert(b"usage".as_slice(), bytes.as_slice()).unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn format_one_usage_row_backfills_resident_body_bytes() {
    let mut fixture = Fixture::new(2);
    let request = crate::put::tests::copy_request(&fixture, 51, Wake::NONE);
    crate::put::tests::submit(&fixture, &request);
    let usage = fixture.store.read(counters::global).unwrap();
    let expected = fixture.store.statistics().unwrap().resident_bytes;
    assert!(expected > 0);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let clock = fixture.clock;
    drop(fixture.store);

    set_legacy_usage(&message, &usage);
    set_format(&message, 1);
    set_format(&ledger, 1);

    fixture.store = Store::open(message, ledger, config, clock, [94; 16]).unwrap();
    assert_eq!(stored_format(&fixture.store, false), CURRENT_FORMAT);
    assert_eq!(fixture.store.statistics().unwrap().resident_bytes, expected);
    crate::put::tests::ack(&fixture, 0, 51, AckDisposition::STORED);
    crate::put::tests::ack(&fixture, 1, 51, AckDisposition::STORED);
    assert_eq!(fixture.store.statistics().unwrap().resident_bytes, 0);
}

fn stored_format(store: &Store, ledger: bool) -> u32 {
    let read = if ledger {
        store.ledger.begin_read().unwrap()
    } else {
        store.db.begin_read().unwrap()
    };
    let bytes = tables::raw_get(&read, schema::META, b"format")
        .unwrap()
        .unwrap();
    u32::from_be_bytes(bytes.as_slice().try_into().unwrap())
}

#[test]
fn previous_format_store_creates_missing_table_and_preserves_queued_mail_and_slots() {
    let fixture = Fixture::new(2);
    let request = crate::put::tests::copy_request(&fixture, 41, Wake::NONE);
    crate::put::tests::submit(&fixture, &request);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let clock = fixture.clock;
    let allocation = fixture.allocation;
    let slots = fixture.slots.clone();
    let usage = fixture.store.read(counters::global).unwrap();
    let queued = fixture
        .store
        .read(|tx| tables::raw_get(tx, schema::COPY_BODIES, &[41; 32]))
        .unwrap()
        .unwrap();
    let slot_rows = slots
        .iter()
        .map(|slot| {
            fixture
                .store
                .read(|tx| tables::raw_get(tx, schema::SLOTS, &schema::slot_key(allocation, *slot)))
                .unwrap()
                .unwrap()
        })
        .collect::<Vec<_>>();
    drop(fixture.store);

    set_legacy_usage(&message, &usage);
    set_format(&message, 0);
    set_format(&ledger, 0);
    let db = redb::Database::create(&message).unwrap();
    let tx = db.begin_write().unwrap();
    assert!(tx.delete_table(schema::RECORD_RETIRED).unwrap());
    tx.commit().unwrap();
    drop(db);

    let store = Store::open(&message, &ledger, config, clock, [91; 16]).unwrap();
    assert_eq!(stored_format(&store, false), CURRENT_FORMAT);
    assert_eq!(stored_format(&store, true), CURRENT_FORMAT);
    assert!(
        store
            .read(|tx| tables::raw_get(tx, schema::RECORD_RETIRED, b"absent"))
            .unwrap()
            .is_none(),
        "the ladder must create the missing table"
    );
    store
        .read(|tx| {
            assert_eq!(
                tables::raw_get(tx, schema::COPY_BODIES, &[41; 32])?,
                Some(queued.clone())
            );
            for (slot, row) in slots.iter().zip(&slot_rows) {
                assert_eq!(
                    tables::raw_get(tx, schema::SLOTS, &schema::slot_key(allocation, *slot))?,
                    Some(row.clone())
                );
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(store.statistics().unwrap().resident_items, 1);
}

#[test]
fn a_zero_length_ledger_cannot_modify_an_existing_message_image() {
    let fixture = Fixture::new(1);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    drop(fixture.store);
    let closed = std::fs::read(&message).unwrap();
    std::fs::rename(&ledger, fixture.dir.path().join("saved-ledger.redb")).unwrap();
    std::fs::write(&ledger, []).unwrap();
    assert!(matches!(
        Store::open(&message, &ledger, config, fixture.clock, [99; 16]),
        Err(StoreError::LedgerMissing)
    ));
    assert!(
        std::fs::read(&message).unwrap() == closed,
        "refused startup changed the closed message image"
    );
    assert_eq!(std::fs::metadata(&ledger).unwrap().len(), 0);
}
