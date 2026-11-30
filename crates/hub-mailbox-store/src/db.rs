//! Current-format opening and serialized Immediate commit boundaries.
//!
//! Only the current image format is opened. An older or unknown image is refused
//! with a start-fresh error, and a newer image is refused before any write. The
//! separate admission ledger survives a missing message image. Neither corruption
//! nor an unknown format causes files to be moved aside or erased.

mod operations;
mod preflight;
mod reopen;

use crate::transaction::WriteTransaction;
use crate::{
    ClockSample, Incarnation, Result, StoreCommit, StoreConfig, StoreError, clock::ClockState,
    schema, tables,
};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::storage_types::counters::GlobalUsage,
};
use redb::{Database, Durability, ReadableDatabase, TableHandle};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

/// The only image format this build writes and opens.
pub(crate) const CURRENT_FORMAT: u32 = 2;
const MARKER: &[u8] = b"format";
const STORE_ID: &[u8] = b"store_id";
const SERVICE_KEY: &[u8] = b"service_key";
const IMAGE: &[u8] = b"incarnation";
const FLOOR: &[u8] = b"clock_floor";
const HOUR_MS: u64 = 3_600_000;
/// Wall time destructive expiry may advance per hour of trusted runtime.
pub(crate) const EXPIRY_CATCH_UP_MS: u64 = 86_400_000;
/// Accumulated process uptime, persisted so idle time is counted on the
/// monotonic clock across restarts, never from wall-clock deltas.
const UPTIME: &[u8] = b"uptime_ms";

/// Fully validated message changes, still invisible until the final Immediate commit.
pub(crate) struct PreparedMessage<T> {
    transaction: redb::WriteTransaction,
    value: T,
    reserve: u64,
}

/// Synchronous persistent mailbox and its independent admission ledger.
pub struct Store {
    pub(crate) db: Database,
    pub(crate) ledger: Database,
    pub(crate) config: StoreConfig,
    pub(crate) writer: Mutex<()>,
    pub(crate) grant_digest_jobs: Mutex<
        std::collections::BTreeMap<
            hub_core::mailbox::ids::AllocationId,
            crate::grants::digest::DigestJob,
        >,
    >,
    pub(crate) authority_reads: crate::records::read_budget::AuthorityReadBudget,
    pub(crate) clock: Mutex<ClockState>,
    /// Uptime persisted when this process opened the store, and the
    /// monotonic reading it is counted from.
    uptime_base: u64,
    uptime_start: u64,
    /// The wall time destructive expiry may reach, counted from (the stored
    /// floor, the uptime) at open or at the operator's last clock
    /// acknowledgement (review round 3).
    pub(crate) expiry_base: Mutex<(u64, u64)>,
    pub(crate) incarnation: Incarnation,
    pub(crate) message_path: PathBuf,
    pub(crate) ledger_path: PathBuf,
    pub(crate) message_disk: std::sync::Arc<crate::capacity::BackendState>,
    pub(crate) ledger_disk: std::sync::Arc<crate::capacity::BackendState>,
    #[cfg(test)]
    pub(crate) test_hook: Option<crate::test_hooks::CommitHook>,
}

impl Store {
    /// Opens the current format, initializing genuinely empty files.
    ///
    /// Supply a fresh random nonzero incarnation for a new/lost message image;
    /// it is ignored on an ordinary restart. A missing ledger beside populated
    /// message data is refused. An older image is refused with a start-fresh
    /// error, and a newer format is refused without a write. Budgeted cache is
    /// shared between both databases.
    pub fn open(
        message_path: impl AsRef<Path>,
        ledger_path: impl AsRef<Path>,
        config: StoreConfig,
        sample: ClockSample,
        fresh_incarnation: [u8; 16],
    ) -> Result<Self> {
        Self::open_images(
            message_path.as_ref(),
            ledger_path.as_ref(),
            config,
            sample,
            fresh_incarnation,
            true,
        )
    }

    fn open_images(
        message_path: &Path,
        ledger_path: &Path,
        config: StoreConfig,
        sample: ClockSample,
        fresh_incarnation: [u8; 16],
        create: bool,
    ) -> Result<Self> {
        if message_path == ledger_path
            || fresh_incarnation == [0; 16]
            || config.store_id.is_zero()
            || config.cache_bytes == 0
            || config.cache_bytes > 512 * 1024 * 1024
            || config.request_pool_bytes > config.record_bytes
        {
            return Err(StoreError::Malformed);
        }
        let encoded = encode_canonical_body(&config.supported_plan)?;
        decode_canonical_body::<hub_core::mailbox::provisioning::Plan>(&encoded)?;
        preflight::validate_paths(message_path, ledger_path, &config)?;
        let ledger_cache = (config.cache_bytes / 8).max(1);
        let mut builder = Database::builder();
        builder.set_cache_size(ledger_cache);
        let (backend, ledger_disk) =
            crate::backend::FileBackend::open(ledger_path, config.capacity_probe.clone(), create)?;
        let ledger = builder.create_with_backend(backend)?;
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes - ledger_cache);
        let (backend, message_disk) =
            crate::backend::FileBackend::open(message_path, config.capacity_probe.clone(), create)?;
        let db = builder.create_with_backend(backend)?;
        let ledger_empty = is_empty(&ledger)?;
        let message_empty = is_empty(&db)?;
        if !create && (ledger_empty || message_empty) {
            return Err(StoreError::Integrity);
        }
        if !message_empty && ledger_empty {
            return Err(StoreError::LedgerMissing);
        }
        if ledger_empty {
            initialize(
                &ledger,
                &config,
                schema::LEDGER_TABLES,
                None,
                sample.wall_ms,
            )?;
        } else {
            open_existing(&ledger, &config, schema::LEDGER_TABLES)?;
        }
        if message_empty {
            initialize(
                &db,
                &config,
                schema::MESSAGE_TABLES,
                Some(fresh_incarnation),
                sample.wall_ms,
            )?;
        } else {
            open_existing(&db, &config, schema::MESSAGE_TABLES)?;
        }
        crate::pools::ensure_total(&db)?;
        crate::fair::ensure_shares(&db, &config)?;
        let read = db.begin_read()?;
        let bytes = tables::raw_get(&read, schema::META, IMAGE)?.ok_or(StoreError::Integrity)?;
        let incarnation = Incarnation(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let floor = load_floor(&read)?.max(load_floor(&ledger.begin_read()?)?);
        let uptime_base = tables::raw_get(&read, schema::META, UPTIME)?
            .map(|bytes| tables::u64_value(&bytes))
            .transpose()?
            .unwrap_or(0);
        drop(read);
        Ok(Self {
            db,
            ledger,
            config,
            writer: Mutex::new(()),
            grant_digest_jobs: Mutex::new(Default::default()),
            authority_reads: Default::default(),
            clock: Mutex::new(ClockState::new(sample, floor)),
            uptime_base,
            uptime_start: sample.monotonic_ms,
            expiry_base: Mutex::new((floor, uptime_base)),
            incarnation,
            message_path: message_path.to_path_buf(),
            ledger_path: ledger_path.to_path_buf(),
            message_disk,
            ledger_disk,
            #[cfg(test)]
            test_hook: None,
        })
    }

    /// Uptime this store has accumulated: persisted uptime plus this process's
    /// monotonic time. A wall-clock step never moves it.
    pub(crate) fn uptime(&self, sample: ClockSample) -> u64 {
        self.uptime_base
            .saturating_add(sample.monotonic_ms.saturating_sub(self.uptime_start))
    }
    /// Whole days of accumulated uptime: the clock idle days are counted on.
    pub(crate) fn service_day(&self, sample: ClockSample) -> u64 {
        self.uptime(sample) / crate::standing::DAY_MS
    }
    /// The wall time destructive expiry may use now: `now`, but never more
    /// than [`EXPIRY_CATCH_UP_MS`] past the stored floor per started hour of
    /// trusted runtime since open (or since the operator's acknowledgement),
    /// so even a trusted clock that jumped far ahead cannot expire the whole
    /// store at once. A normal restart catches up within the first hour.
    pub(crate) fn expiry_now(&self, now: u64, sample: ClockSample) -> Result<u64> {
        let (wall, uptime) = *self.expiry_base.lock().map_err(|_| StoreError::Poisoned)?;
        let hours = self.uptime(sample).saturating_sub(uptime) / HOUR_MS;
        Ok(
            now.min(
                wall.saturating_add(hours.saturating_add(1).saturating_mul(EXPIRY_CATCH_UP_MS)),
            ),
        )
    }

    fn stamp_uptime(&self, tx: &WriteTransaction, sample: ClockSample) -> Result<()> {
        let uptime = self.uptime(sample);
        let stored = tables::raw_get(tx, schema::META, UPTIME)?
            .map(|bytes| tables::u64_value(&bytes))
            .transpose()?
            .unwrap_or(0);
        if uptime > stored {
            tables::raw_put(tx, schema::META, UPTIME, &uptime.to_be_bytes())?;
        }
        Ok(())
    }

    /// Stable message-image identity for this normal open/restart.
    pub const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }
    /// Configured public identity and bounded operating profile.
    pub const fn config(&self) -> &StoreConfig {
        &self.config
    }

    pub(crate) fn lock_writer(&self) -> Result<MutexGuard<'_, ()>> {
        self.writer.lock().map_err(|_| StoreError::Poisoned)
    }
    pub(crate) fn read<T>(
        &self,
        run: impl FnOnce(&redb::ReadTransaction) -> Result<T>,
    ) -> Result<T> {
        run(&self.db.begin_read()?)
    }
    pub(crate) fn write<T>(
        &self,
        sample: ClockSample,
        admission: bool,
        run: impl FnOnce(&WriteTransaction, u64) -> Result<T>,
    ) -> Result<StoreCommit<T>> {
        let _guard = self.lock_writer()?;
        self.write_locked(sample, admission, run)
    }
    pub(crate) fn time(&self, sample: ClockSample, admission: bool) -> Result<u64> {
        self.clock
            .lock()
            .map_err(|_| StoreError::Poisoned)?
            .observe(sample, admission)
    }
    /// Authenticated time correction is omitted while the server clock is unhealthy.
    pub fn time_for_reply(&self, sample: ClockSample) -> Result<Option<u64>> {
        let mut clock = self.clock.lock().map_err(|_| StoreError::Poisoned)?;
        if clock.healthy(sample) {
            Ok(Some(clock.observe(sample, false)?))
        } else {
            Ok(None)
        }
    }
    /// The free bytes a message commit must leave: the inbox reserve for record and
    /// control growth, the smaller body floor for inbox body growth, none otherwise.
    pub(crate) fn message_reserve(&self, tx: &WriteTransaction) -> Result<u64> {
        Ok(if tx.protects_headroom()? {
            self.config.inbox_reserve_bytes
        } else if tx.grows_bodies()? {
            self.config.body_floor_bytes
        } else {
            0
        })
    }

    pub(crate) fn write_locked<T>(
        &self,
        sample: ClockSample,
        admission: bool,
        run: impl FnOnce(&WriteTransaction, u64) -> Result<T>,
    ) -> Result<StoreCommit<T>> {
        let now = self.time(sample, admission)?;
        let tx = WriteTransaction::new(self.db.begin_write()?)?;
        tx.set_service_day(self.service_day(sample));
        let value = run(&tx, now)?;
        tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
        self.stamp_uptime(&tx, sample)?;
        let _protection = self.message_disk.protect(self.message_reserve(&tx)?);
        self.message_disk.check_write(tx.preflight_bytes()?)?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeMessage)?;
        tx.commit()?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::AfterMessage)?;
        Ok(StoreCommit { value })
    }
    /// Stages and checks the complete message image before a separate control floor advances.
    /// The caller must hold `writer` through the subsequent ledger and message commits.
    pub(crate) fn prepare_message_locked<T>(
        &self,
        sample: ClockSample,
        run: impl FnOnce(&WriteTransaction, u64) -> Result<T>,
    ) -> Result<PreparedMessage<T>> {
        let now = self.time(sample, false)?;
        let tx = WriteTransaction::new(self.db.begin_write()?)?;
        tx.set_service_day(self.service_day(sample));
        let value = run(&tx, now)?;
        tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
        self.stamp_uptime(&tx, sample)?;
        let reserve = self.message_reserve(&tx)?;
        let _protection = self.message_disk.protect(reserve);
        self.message_disk.check_write(tx.preflight_bytes()?)?;
        let transaction = tx.prepare()?;
        Ok(PreparedMessage {
            transaction,
            value,
            reserve,
        })
    }

    /// Publishes already validated message changes after the replay floor is durable.
    pub(crate) fn commit_prepared_message<T>(
        &self,
        staged: PreparedMessage<T>,
    ) -> Result<StoreCommit<T>> {
        let _protection = self.message_disk.protect(staged.reserve);
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeMessage)?;
        staged.transaction.commit()?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::AfterMessage)?;
        Ok(StoreCommit {
            value: staged.value,
        })
    }

    pub(crate) fn ledger_write_locked<T>(
        &self,
        sample: ClockSample,
        admission: bool,
        run: impl FnOnce(&WriteTransaction, u64) -> Result<T>,
    ) -> Result<StoreCommit<T>> {
        let now = self.time(sample, admission)?;
        let tx = WriteTransaction::new(self.ledger.begin_write()?)?;
        let value = run(&tx, now)?;
        tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
        let _protection = self.ledger_disk.protect(if tx.protects_headroom()? {
            self.config.inbox_reserve_bytes
        } else {
            0
        });
        self.ledger_disk.check_write(tx.preflight_bytes()?)?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::BeforeLedger)?;
        tx.commit()?;
        #[cfg(test)]
        self.checkpoint(crate::test_hooks::CommitPoint::AfterLedger)?;
        Ok(StoreCommit { value })
    }
}

fn load_floor(read: &redb::ReadTransaction) -> Result<u64> {
    let bytes = tables::raw_get(read, schema::META, FLOOR)?.ok_or(StoreError::Integrity)?;
    tables::u64_value(&bytes)
}
fn is_empty(db: &Database) -> Result<bool> {
    Ok(db.begin_read()?.list_tables()?.next().is_none())
}
fn initialize(
    db: &Database,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
    incarnation: Option<[u8; 16]>,
    now: u64,
) -> Result<()> {
    let mut tx = db.begin_write()?;
    tx.set_durability(Durability::Immediate)?;
    for definition in definitions {
        tx.open_table(*definition)?;
    }
    let tx = WriteTransaction::new(tx)?;
    tables::raw_put(&tx, schema::META, MARKER, &CURRENT_FORMAT.to_be_bytes())?;
    tables::raw_put(&tx, schema::META, STORE_ID, config.store_id.as_bytes())?;
    tables::raw_put(
        &tx,
        schema::META,
        SERVICE_KEY,
        config.service_key.as_bytes(),
    )?;
    tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
    if let Some(incarnation) = incarnation {
        tables::raw_put(&tx, schema::META, IMAGE, &incarnation)?;
        tables::put(&tx, schema::META, b"usage", &GlobalUsage::empty())?;
    }
    tx.commit()?;
    Ok(())
}
/// Refuses anything but the current image without requiring its tables. Used by
/// the read-only startup preflight.
fn validate_existing(
    db: &impl ReadableDatabase,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
) -> Result<()> {
    let read = db.begin_read()?;
    match marker(&read)? {
        Some(found) if found == CURRENT_FORMAT => validate_current(&read, config, definitions),
        Some(found) if found > CURRENT_FORMAT => Err(StoreError::NewerFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        Some(found) => Err(StoreError::UnsupportedFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        None => Err(StoreError::Format),
    }
}

/// Opens an existing image only at the current format.
fn open_existing(
    db: &Database,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
) -> Result<()> {
    let read = db.begin_read()?;
    let found = marker(&read)?;
    drop(read);
    match found {
        Some(found) if found == CURRENT_FORMAT => validate_image(db, config, definitions),
        Some(found) if found > CURRENT_FORMAT => Err(StoreError::NewerFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        Some(found) => Err(StoreError::UnsupportedFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        None => Err(StoreError::Format),
    }
}

pub(crate) fn validate_image(
    db: &impl ReadableDatabase,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
) -> Result<()> {
    let read = db.begin_read()?;
    validate_current(&read, config, definitions)
}

fn validate_current(
    read: &redb::ReadTransaction,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
) -> Result<()> {
    let found = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if !definitions.iter().all(|table| found.contains(table.name())) {
        return Err(StoreError::Format);
    }
    if marker(read)? != Some(CURRENT_FORMAT) {
        return Err(StoreError::Format);
    }
    validate_identity(read, config)
}

fn validate_identity(read: &redb::ReadTransaction, config: &StoreConfig) -> Result<()> {
    if tables::raw_get(read, schema::META, STORE_ID)?.as_deref()
        != Some(config.store_id.as_bytes().as_slice())
        || tables::raw_get(read, schema::META, SERVICE_KEY)?.as_deref()
            != Some(config.service_key.as_bytes().as_slice())
    {
        return Err(StoreError::Identity);
    }
    Ok(())
}

fn marker(read: &redb::ReadTransaction) -> Result<Option<u32>> {
    let bytes = match tables::raw_get(read, schema::META, MARKER) {
        Ok(bytes) => bytes,
        Err(StoreError::Table(redb::TableError::TableDoesNotExist(_))) => {
            return Err(StoreError::Format);
        }
        Err(error) => return Err(error),
    };
    bytes
        .map(|bytes| {
            <[u8; 4]>::try_from(bytes.as_slice())
                .map(u32::from_be_bytes)
                .map_err(|_| StoreError::Format)
        })
        .transpose()
}

#[cfg(test)]
mod durability_tests;

#[cfg(test)]
mod identity_tests;

#[cfg(test)]
mod reopen_tests;

#[cfg(feature = "swarm-hooks")]
impl Store {
    /// Fail exactly one physical message-database write; the returned counter proves injection.
    pub fn swarm_fail_next_write(
        &self,
    ) -> std::io::Result<std::sync::Arc<std::sync::atomic::AtomicU64>> {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        let hits = Arc::new(AtomicU64::new(0));
        let observed = hits.clone();
        self.message_disk
            .set_fault_hook(Some(Arc::new(move |event| {
                if event == crate::capacity::BackendEvent::BeforeWrite
                    && observed
                        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    return Err(std::io::Error::other(
                        "swarm one-shot mailbox write failure",
                    ));
                }
                Ok(())
            })))?;
        Ok(hits)
    }
}

#[cfg(all(test, feature = "swarm-hooks"))]
mod swarm_write_tests {
    #[test]
    #[allow(clippy::unwrap_used)]
    fn write_fault_is_once_and_scoped_to_its_store() {
        use crate::capacity::BackendEvent;
        let first = crate::test_support::Fixture::new(1);
        let other = crate::test_support::Fixture::new(1);
        let hits = first.store.swarm_fail_next_write().unwrap();
        other
            .store
            .message_disk
            .notify(BackendEvent::BeforeWrite)
            .unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(
            first
                .store
                .message_disk
                .notify(BackendEvent::BeforeWrite)
                .is_err()
        );
        first
            .store
            .message_disk
            .notify(BackendEvent::BeforeWrite)
            .unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
