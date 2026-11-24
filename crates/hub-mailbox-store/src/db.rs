//! Release-format opening and serialized Immediate commit boundaries.
//!
//! An older image is migrated in one Immediate transaction and stamped current.
//! A newer image is refused before any write. The separate admission ledger
//! survives a missing message image. Neither corruption nor an unknown format
//! causes files to be moved aside or erased.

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
    mailbox::storage_types::{
        counters::{GlobalUsage, decode_global_usage_v1},
        data_rows::CopyMetaRow,
    },
};
use redb::{Database, Durability, ReadableDatabase, TableHandle};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

/// First release format. Pre-release development images are not part of the ladder.
pub(crate) const CURRENT_FORMAT: u32 = 3;
const MARKER: &[u8] = b"format";
const STORE_ID: &[u8] = b"store_id";
const SERVICE_KEY: &[u8] = b"service_key";
const IMAGE: &[u8] = b"incarnation";
const FLOOR: &[u8] = b"clock_floor";

/// Which image a ladder step is running on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FormatImage {
    Message,
    Ledger,
}

/// One in-order format step. Table additions need no closure: every step starts
/// by opening the current table set, which creates any missing table.
struct FormatStep {
    from: u32,
    to: u32,
    rows: Option<fn(&WriteTransaction, FormatImage) -> Result<()>>,
}

/// The ordered ladder from the pre-ladder baseline to [`CURRENT_FORMAT`].
const FORMAT_STEPS: &[FormatStep] = &[
    FormatStep {
        from: 0,
        to: 1,
        rows: None,
    },
    FormatStep {
        from: 1,
        to: 2,
        rows: Some(add_resident_body_bytes),
    },
    FormatStep {
        from: 2,
        to: 3,
        rows: Some(add_record_allocations),
    },
];

/// Counts allocations with charged record bytes for the record fair share.
fn add_record_allocations(tx: &WriteTransaction, image: FormatImage) -> Result<()> {
    if !matches!(image, FormatImage::Message) {
        return Ok(());
    }
    let bytes = tables::raw_get(tx, schema::META, b"usage")?.ok_or(StoreError::Integrity)?;
    // A format-1 image is upgraded by the previous ladder step into the current
    // row, while a native format-2 row predates the holder counter. Accept both
    // once; no second named shadow type is kept.
    let mut usage: GlobalUsage = match decode_canonical_body(&bytes) {
        Ok(usage) => usage,
        Err(_) => {
            let legacy: (
                u64,
                u64,
                u64,
                u64,
                u64,
                u64,
                u32,
                hub_core::codec::OpaqueExtensions,
            ) = postcard::from_bytes(&bytes).map_err(|_| StoreError::Integrity)?;
            GlobalUsage {
                terminal_entries: legacy.0,
                terminal_bytes: legacy.1,
                record_bytes: legacy.2,
                record_steady_bytes: legacy.3,
                control_bytes: legacy.4,
                resident_body_bytes: legacy.5,
                allocations: legacy.6,
                record_allocations: 0,
                ext: legacy.7,
            }
        }
    };
    let mut holders = 0_u32;
    let mut after = None;
    loop {
        let rows = tables::scan_prefix(
            tx,
            schema::ALLOCATION_USAGE,
            &[],
            after.as_deref(),
            512,
            1024 * 1024,
        )?;
        if rows.is_empty() {
            break;
        }
        for (_, bytes) in &rows {
            let allocation: hub_core::mailbox::storage_types::counters::AllocationUsage =
                decode_canonical_body(bytes)?;
            if allocation.record_bytes > 0 {
                holders = holders.checked_add(1).ok_or(StoreError::Integrity)?;
            }
        }
        after = rows.last().map(|(key, _)| key.clone());
    }
    usage.record_allocations = holders;
    tables::put(tx, schema::META, b"usage", &usage)
}

/// Rebuilds the format-1 global resident charge from the copy-meta rows.
fn add_resident_body_bytes(tx: &WriteTransaction, image: FormatImage) -> Result<()> {
    if !matches!(image, FormatImage::Message) {
        return Ok(());
    }
    let bytes = tables::raw_get(tx, schema::META, b"usage")?.ok_or(StoreError::Integrity)?;
    let mut usage = decode_global_usage_v1(&bytes)?;
    let mut after = None;
    let mut total = 0_u64;
    loop {
        let rows = tables::scan_prefix(
            tx,
            schema::COPY_META,
            &[],
            after.as_deref(),
            512,
            1024 * 1024,
        )?;
        if rows.is_empty() {
            break;
        }
        for (key, _) in &rows {
            let row: CopyMetaRow =
                tables::get(tx, schema::COPY_META, key)?.ok_or(StoreError::Integrity)?;
            total = total
                .checked_add(row.charged_bytes)
                .ok_or(StoreError::Integrity)?;
        }
        after = rows.last().map(|(key, _)| key.clone());
    }
    usage.resident_body_bytes = total;
    tables::put(tx, schema::META, b"usage", &usage)
}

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
    pub(crate) grant_digest_job: Mutex<Option<crate::grants::digest::DigestJob>>,
    pub(crate) authority_reads: crate::records::read_budget::AuthorityReadBudget,
    clock: Mutex<ClockState>,
    pub(crate) incarnation: Incarnation,
    pub(crate) message_path: PathBuf,
    pub(crate) ledger_path: PathBuf,
    pub(crate) message_disk: std::sync::Arc<crate::capacity::BackendState>,
    pub(crate) ledger_disk: std::sync::Arc<crate::capacity::BackendState>,
    #[cfg(test)]
    pub(crate) test_hook: Option<crate::test_hooks::CommitHook>,
}

impl Store {
    /// Opens the current format, upgrading a known older image and initializing
    /// genuinely empty files.
    ///
    /// Supply a fresh random nonzero incarnation for a new/lost message image;
    /// it is ignored on an ordinary restart. A missing ledger beside populated
    /// message data is refused. A newer format is refused without a write.
    /// Budgeted cache is shared between both databases.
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
            || config.replacement_reserve > config.record_bytes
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
            open_existing(&ledger, &config, schema::LEDGER_TABLES, FormatImage::Ledger)?;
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
            open_existing(&db, &config, schema::MESSAGE_TABLES, FormatImage::Message)?;
        }
        crate::pools::ensure_total(&db)?;
        let read = db.begin_read()?;
        let bytes = tables::raw_get(&read, schema::META, IMAGE)?.ok_or(StoreError::Integrity)?;
        let incarnation = Incarnation(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let floor = load_floor(&read)?.max(load_floor(&ledger.begin_read()?)?);
        drop(read);
        Ok(Self {
            db,
            ledger,
            config,
            writer: Mutex::new(()),
            grant_digest_job: Mutex::new(None),
            authority_reads: Default::default(),
            clock: Mutex::new(ClockState::new(sample, floor)),
            incarnation,
            message_path: message_path.to_path_buf(),
            ledger_path: ledger_path.to_path_buf(),
            message_disk,
            ledger_disk,
            #[cfg(test)]
            test_hook: None,
        })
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
    pub(crate) fn write_locked<T>(
        &self,
        sample: ClockSample,
        admission: bool,
        run: impl FnOnce(&WriteTransaction, u64) -> Result<T>,
    ) -> Result<StoreCommit<T>> {
        let now = self.time(sample, admission)?;
        let tx = WriteTransaction::new(self.db.begin_write()?)?;
        let value = run(&tx, now)?;
        tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
        let _protection = self.message_disk.protect(if tx.protects_headroom()? {
            self.config.inbox_reserve_bytes
        } else {
            0
        });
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
        let value = run(&tx, now)?;
        tables::raw_put(&tx, schema::META, FLOOR, &now.to_be_bytes())?;
        let reserve = if tx.protects_headroom()? {
            self.config.inbox_reserve_bytes
        } else {
            0
        };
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
/// Refuses a newer image and accepts a known older one without requiring its
/// not-yet-created tables. Used by the read-only startup preflight.
fn validate_existing(
    db: &impl ReadableDatabase,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
) -> Result<()> {
    let read = db.begin_read()?;
    match marker(&read)? {
        Some(found) if found == CURRENT_FORMAT => validate_current(&read, config, definitions),
        Some(found) if found < CURRENT_FORMAT => {
            check_ladder(found)?;
            validate_identity(&read, config)
        }
        Some(found) => Err(StoreError::NewerFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        None => Err(StoreError::Format),
    }
}

/// Opens an existing image at the current format or migrates a known older one.
fn open_existing(
    db: &Database,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
    image: FormatImage,
) -> Result<()> {
    let read = db.begin_read()?;
    let found = marker(&read)?;
    drop(read);
    match found {
        Some(found) if found == CURRENT_FORMAT => validate_image(db, config, definitions),
        Some(found) if found < CURRENT_FORMAT => {
            migrate_image(db, config, definitions, found, image)
        }
        Some(found) => Err(StoreError::NewerFormat {
            found,
            current: CURRENT_FORMAT,
        }),
        None => Err(StoreError::Format),
    }
}

/// Creates every current table and runs the ladder from `from` to current in one
/// Immediate transaction, then stamps the current marker.
fn migrate_image(
    db: &Database,
    config: &StoreConfig,
    definitions: &[schema::BytesTable],
    from: u32,
    image: FormatImage,
) -> Result<()> {
    validate_identity_on_open(db, config)?;
    check_ladder(from)?;
    let mut tx = db.begin_write()?;
    tx.set_durability(Durability::Immediate)?;
    for definition in definitions {
        tx.open_table(*definition)?;
    }
    let tx = WriteTransaction::new(tx)?;
    let mut format = from;
    while format != CURRENT_FORMAT {
        let step = FORMAT_STEPS.iter().find(|step| step.from == format).ok_or(
            StoreError::UnsupportedFormat {
                found: from,
                current: CURRENT_FORMAT,
            },
        )?;
        if let Some(rows) = step.rows {
            rows(&tx, image)?;
        }
        format = step.to;
    }
    tables::raw_put(&tx, schema::META, MARKER, &CURRENT_FORMAT.to_be_bytes())?;
    tx.commit()?;
    validate_image(db, config, definitions)
}

/// Rejects a ladder with a missing or non-progressing step before any write.
fn check_ladder(from: u32) -> Result<()> {
    let mut format = from;
    while format != CURRENT_FORMAT {
        let step = FORMAT_STEPS.iter().find(|step| step.from == format).ok_or(
            StoreError::UnsupportedFormat {
                found: from,
                current: CURRENT_FORMAT,
            },
        )?;
        if step.to <= format || step.to > CURRENT_FORMAT {
            return Err(StoreError::UnsupportedFormat {
                found: from,
                current: CURRENT_FORMAT,
            });
        }
        format = step.to;
    }
    Ok(())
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

fn validate_identity_on_open(db: &impl ReadableDatabase, config: &StoreConfig) -> Result<()> {
    let read = db.begin_read()?;
    validate_identity(&read, config)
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
