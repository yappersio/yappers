//! Verified backups precede in-place maintenance; collisions and missing images never become fresh stores.

#![allow(clippy::unwrap_used)]

use super::*;
use crate::{ClockSample, StoreConfig, test_support::Fixture};
use std::{fs, sync::Arc};

const FUTURE: crate::schema::BytesTable = redb::TableDefinition::new("mailbox.future-control");

#[test]
fn backup_and_original_keep_incarnation_signed_rows_and_future_table_bytes() {
    let backup_root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(1);
    let incarnation = fixture.store.incarnation();
    let config = fixture.store.config().clone();
    let clock = fixture.clock;
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let future = [0x81, 0x7f, 3, 9, 42];
    fixture
        .store
        .write(clock, false, |tx, _| {
            tables::raw_put(tx, FUTURE, b"future", &future)
        })
        .unwrap()
        .into_outcome();
    let report = fixture
        .store
        .compact_stopped(backup_root.path().join("saved"))
        .unwrap();
    assert_eq!(report.backup_message.file_name().unwrap(), "messages.redb");
    assert_eq!(report.backup_ledger.file_name().unwrap(), "ledger.redb");
    assert!(report.message_after <= report.message_before);
    assert!(report.ledger_after <= report.ledger_before);
    assert_eq!(
        fs::metadata(&report.backup_message).unwrap().len(),
        report.message_before
    );
    assert_eq!(
        fs::metadata(&report.backup_ledger).unwrap().len(),
        report.ledger_before
    );
    for (messages, admission) in [
        (message, ledger),
        (report.backup_message, report.backup_ledger),
    ] {
        let store = Store::open(messages, admission, config.clone(), clock, [99; 16]).unwrap();
        assert_eq!(store.incarnation(), incarnation);
        assert_eq!(
            combined_digest(&store.db, &store.ledger).unwrap(),
            report.verified_digest
        );
        assert_eq!(
            store
                .read(|tx| tables::raw_get(tx, FUTURE, b"future"))
                .unwrap()
                .unwrap(),
            future
        );
        let control = store
            .read(|tx| store.current_allocation(tx, fixture.allocation))
            .unwrap();
        assert_eq!(
            control.roster.as_bytes(),
            hub_core::codec::encode_canonical_body(&fixture.roster).unwrap()
        );
    }
}

#[test]
fn compaction_requires_backup_and_target_allowances_plus_margin_before_copying() {
    let backup_root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::new(1);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let incarnation = fixture.store.incarnation();
    let source_bytes = fs::metadata(&message).unwrap().len() + fs::metadata(&ledger).unwrap().len();
    let insufficient = source_bytes * 2 + config.inbox_reserve_bytes - 1;
    fixture.store.config.capacity_probe = Some(Arc::new(move |_| Ok(insufficient)));
    let directory = backup_root.path().join("saved");
    assert!(matches!(
        fixture.store.compact_stopped(&directory),
        Err(StoreError::Full)
    ));
    assert!(!directory.join("messages.redb").exists());
    assert!(!directory.join("ledger.redb").exists());
    let store = Store::open(message, ledger, config, fixture.clock, [99; 16]).unwrap();
    assert_eq!(store.incarnation(), incarnation);
    assert!(
        store
            .read(|tx| store.current_allocation(tx, fixture.allocation))
            .is_ok()
    );
}

#[test]
fn nonempty_backup_and_original_paths_are_rejected_without_overwrite() {
    for original_path in [false, true] {
        let backup_root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(1);
        let message = fixture.message_path();
        let ledger = fixture.ledger_path();
        let config = fixture.store.config().clone();
        let incarnation = fixture.store.incarnation();
        let destination = if original_path {
            message.clone()
        } else {
            backup_root.path().join("saved")
        };
        if !original_path {
            fs::create_dir(&destination).unwrap();
            fs::write(
                destination.join("messages.redb"),
                b"never overwrite this backup",
            )
            .unwrap();
        }
        let result = fixture.store.compact_stopped(&destination);
        if original_path {
            assert!(matches!(result, Err(StoreError::Malformed)));
        } else {
            assert!(matches!(result, Err(StoreError::Conflict)));
            assert_eq!(
                fs::read(destination.join("messages.redb")).unwrap(),
                b"never overwrite this backup"
            );
        }
        let store = Store::open(message, ledger, config, fixture.clock, [99; 16]).unwrap();
        assert_eq!(store.incarnation(), incarnation);
    }
}

#[test]
fn maintenance_open_never_initializes_missing_empty_or_wrong_format_backup_images() {
    let backup_root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(1);
    let message = fixture.message_path();
    let ledger = fixture.ledger_path();
    let config = fixture.store.config().clone();
    let clock = fixture.clock;
    let report = fixture
        .store
        .compact_stopped(backup_root.path().join("saved"))
        .unwrap();
    let missing = backup_root.path().join("missing.redb");
    assert!(backup::ReadOnlyImages::open(&missing, &report.backup_ledger, &config).is_err());
    assert!(!missing.exists());
    let empty = backup_root.path().join("empty.redb");
    fs::write(&empty, []).unwrap();
    assert!(matches!(
        backup::ReadOnlyImages::open(&empty, &report.backup_ledger, &config),
        Err(StoreError::Integrity)
    ));
    assert_eq!(fs::metadata(&empty).unwrap().len(), 0);
    change_backup_marker(
        &report.backup_message,
        &report.backup_ledger,
        config.clone(),
        clock,
    );
    let copied =
        backup::ReadOnlyImages::open(&report.backup_message, &report.backup_ledger, &config)
            .unwrap();
    assert!(matches!(copied.validate(&config), Err(StoreError::Format)));
    let current = Store::open(message, ledger, config, clock, [99; 16]).unwrap();
    assert_eq!(
        combined_digest(&current.db, &current.ledger).unwrap(),
        report.verified_digest
    );
}

fn change_backup_marker(message: &Path, ledger: &Path, config: StoreConfig, clock: ClockSample) {
    let backup = Store::open(message, ledger, config, clock, [99; 16]).unwrap();
    backup
        .write(clock, false, |tx, _| {
            tables::raw_put(tx, schema::META, b"format", &999_u32.to_be_bytes())
        })
        .unwrap()
        .into_outcome();
}
