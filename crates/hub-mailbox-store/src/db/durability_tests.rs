//! Real fsync ordering and power loss of unsynced bytes exercise production Store commits.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    backend::power_loss::PowerLossBackend,
    capacity::{BackendEvent, BackendState},
    data,
    group::tests::put,
    test_support::Fixture,
};
use hub_core::mailbox::{copy::SizeClass, ids::CopyId};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn count_syncs(disk: &BackendState) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    disk.set_fault_hook(Some(Arc::new(move |event| {
        if event == BackendEvent::AfterSync {
            observed.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    })))
    .unwrap();
    count
}

#[test]
fn real_message_ledger_and_group_success_each_follow_a_completed_file_sync() {
    let f = Fixture::new(1);
    let message_syncs = count_syncs(&f.store.message_disk);
    let ledger_syncs = count_syncs(&f.store.ledger_disk);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::META, b"sync-message", b"committed")
        })
        .unwrap()
        .into_outcome();
    assert!(message_syncs.load(Ordering::SeqCst) > 0);
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::raw_put(tx, schema::META, b"sync-ledger", b"committed")
            })
            .unwrap()
            .into_outcome();
    }
    assert!(ledger_syncs.load(Ordering::SeqCst) > 0);
    let before = message_syncs.load(Ordering::SeqCst);
    let results = f
        .store
        .commit_group(
            f.clock,
            &[
                put(&f, 161, SizeClass::KIB_1),
                put(&f, 162, SizeClass::KIB_1),
            ],
        )
        .unwrap()
        .into_outcome();
    assert!(results.iter().all(Result::is_ok));
    assert!(message_syncs.load(Ordering::SeqCst) > before);
}

struct Disks {
    message: PowerLossBackend,
    ledger: PowerLossBackend,
}

impl Disks {
    fn new(message: Vec<u8>, ledger: Vec<u8>) -> Self {
        Self {
            message: PowerLossBackend::new(message),
            ledger: PowerLossBackend::new(ledger),
        }
    }

    fn cut_power(&self) {
        self.message.cut_power();
        self.ledger.cut_power();
    }

    fn recovered(&self) -> Self {
        Self::new(self.message.durable_image(), self.ledger.durable_image())
    }

    fn open(&self, config: StoreConfig, sample: ClockSample, directory: &Path) -> Store {
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes / 2);
        let db = builder.create_with_backend(self.message.clone()).unwrap();
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes / 2);
        let ledger = builder.create_with_backend(self.ledger.clone()).unwrap();
        validate_image(&db, &config, schema::MESSAGE_TABLES).unwrap();
        validate_image(&ledger, &config, schema::LEDGER_TABLES).unwrap();
        let read = db.begin_read().unwrap();
        let incarnation = Incarnation(
            tables::raw_get(&read, schema::META, IMAGE)
                .unwrap()
                .unwrap()
                .try_into()
                .unwrap(),
        );
        let floor = load_floor(&read)
            .unwrap()
            .max(load_floor(&ledger.begin_read().unwrap()).unwrap());
        drop(read);
        let message_path = directory.join("messages.redb");
        let ledger_path = directory.join("ledger.redb");
        Store {
            db,
            ledger,
            message_disk: Arc::new(BackendState::new(
                message_path.clone(),
                config.capacity_probe.clone(),
            )),
            ledger_disk: Arc::new(BackendState::new(
                ledger_path.clone(),
                config.capacity_probe.clone(),
            )),
            config,
            writer: Mutex::new(()),
            grant_digest_jobs: Mutex::new(Default::default()),
            authority_reads: Default::default(),
            clock: Mutex::new(ClockState::new(sample, floor)),
            uptime_base: 0,
            uptime_start: sample.monotonic_ms,
            expiry_base: Mutex::new((floor, 0)),
            incarnation,
            message_path,
            ledger_path,
            test_hook: None,
        }
    }
}

fn simulated_fixture() -> (Fixture, Disks) {
    let mut f = Fixture::new(1);
    let config = f.store.config.clone();
    let message = f.message_path();
    let ledger = f.ledger_path();
    drop(f.store);
    let disks = Disks::new(
        std::fs::read(message).unwrap(),
        std::fs::read(ledger).unwrap(),
    );
    f.store = disks.open(config, f.clock, f.dir.path());
    (f, disks)
}

#[test]
fn every_reported_message_ledger_and_group_commit_survives_simulated_power_loss() {
    let (mut f, disks) = simulated_fixture();
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(tx, schema::META, b"power-message", b"durable")
        })
        .unwrap()
        .into_outcome();
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::raw_put(tx, schema::META, b"power-ledger", b"durable")
            })
            .unwrap()
            .into_outcome();
    }
    let results = f
        .store
        .commit_group(
            f.clock,
            &[
                put(&f, 163, SizeClass::KIB_1),
                put(&f, 164, SizeClass::KIB_1),
            ],
        )
        .unwrap()
        .into_outcome();
    assert!(results.iter().all(Result::is_ok));
    let config = f.store.config.clone();
    disks.cut_power();
    drop(f.store);
    let recovered = disks.recovered();
    f.store = recovered.open(config, f.clock, f.dir.path());
    assert_eq!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::META, b"power-message"))
            .unwrap()
            .unwrap(),
        b"durable"
    );
    assert_eq!(
        tables::raw_get(
            &f.store.ledger.begin_read().unwrap(),
            schema::META,
            b"power-ledger"
        )
        .unwrap()
        .unwrap(),
        b"durable"
    );
    for id in [163, 164] {
        assert!(
            f.store
                .read(|tx| data::retained(tx, CopyId::from_bytes([id; 32]), f.clock.wall_ms))
                .unwrap()
        );
    }
}

#[test]
fn an_unsynced_redb_write_and_failed_store_sync_are_not_mistaken_for_durability() {
    let (mut f, disks) = simulated_fixture();
    let mut tx = f.store.db.begin_write().unwrap();
    tx.set_durability(Durability::None).unwrap();
    tx.open_table(schema::META)
        .unwrap()
        .insert(b"unsynced".as_slice(), b"lost".as_slice())
        .unwrap();
    tx.commit().unwrap();
    disks.message.fail_next_sync();
    assert!(
        f.store
            .write(f.clock, false, |tx, _| {
                tables::raw_put(tx, schema::META, b"failed-sync", b"not-accepted")
            })
            .is_err()
    );
    let config = f.store.config.clone();
    disks.cut_power();
    drop(f.store);
    let recovered = disks.recovered();
    f.store = recovered.open(config, f.clock, f.dir.path());
    for key in [b"unsynced".as_slice(), b"failed-sync".as_slice()] {
        assert!(
            f.store
                .read(|tx| tables::raw_get(tx, schema::META, key))
                .unwrap()
                .is_none()
        );
    }
}
