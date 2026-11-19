//! Opens the old store without changing it, and scans its seed tables one row at a time.
//!
//! The old `hub.redb` opens read-only first. redb refuses an unclean file with
//! `RepairAborted` without writing; salvage then copies the file into `salvage-work/` and lets
//! redb repair the copy. A file that opens neither way is reported unreadable, and the caller
//! still tries the vault and the settings files.

use std::{
    fs,
    path::{Path, PathBuf},
};

use redb::{DatabaseError, ReadableDatabase, ReadableTable, TableError};

use super::{
    report::{DatabaseReport, SalvageReport, TableReport},
    seeds::{SEED_TABLES, SeedDecoder, SeedTable, SeedTableKind},
};
use crate::{StoreError, StoreResult, schema};

/// The database file inside a data folder.
const DATABASE_FILE: &str = "hub.redb";
/// The folder salvage may write in: the new data folder's own working area.
pub const SALVAGE_WORK_DIR: &str = "salvage-work";
/// Free space kept beside a copy, so a full disk is not filled to the last byte.
const COPY_HEADROOM_BYTES: u64 = 32 * 1024 * 1024;

/// One seeded reader over an old data folder.
pub struct SalvageReader {
    source: PathBuf,
    work: PathBuf,
}

/// What kind of database handle a scan used.
enum OpenDatabase {
    ReadOnly(redb::ReadOnlyDatabase),
    Repaired(redb::Database),
}

impl OpenDatabase {
    fn begin_read(&self) -> Result<redb::ReadTransaction, StoreError> {
        match self {
            Self::ReadOnly(database) => Ok(database.begin_read()?),
            Self::Repaired(database) => Ok(database.begin_read()?),
        }
    }

    fn load_context(&self) -> super::decoder::SeedContext {
        match self {
            Self::ReadOnly(database) => super::decoder::SeedContext::load(database),
            Self::Repaired(database) => super::decoder::SeedContext::load(database),
        }
    }
}

/// The result of scanning one old folder.
pub struct SalvageScan {
    pub report: SalvageReport,
    /// A repaired copy of the database, when redb refused the original unmodified.
    pub repaired_copy: Option<PathBuf>,
}

impl SalvageReader {
    #[must_use]
    pub fn new(source: impl Into<PathBuf>, work: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            work: work.into(),
        }
    }

    /// The folder this reader reads. Never written.
    #[must_use]
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// The working folder this reader may write in.
    #[must_use]
    pub fn work(&self) -> &Path {
        &self.work
    }

    /// Reads the old store's seed tables and answers a report. A damaged table, row or page is
    /// counted; none of them fails the scan.
    pub fn scan(&self) -> StoreResult<SalvageScan> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.scan_inner())) {
            Ok(result) => result,
            Err(_) => {
                // redb itself may panic on a page that cannot exist. A scan never takes the app
                // down with it: every database category is unreadable, keys and settings remain.
                tracing::warn!("salvage: the database reader panicked; reporting it unreadable");
                let mut report = SalvageReport::default();
                report.database.unreadable = true;
                report.database.detail =
                    Some("the old database reader stopped unexpectedly".to_owned());
                report.finish_categories(SEED_TABLES, &super::report::SalvageCategory::ALL);
                Ok(SalvageScan {
                    report,
                    repaired_copy: None,
                })
            }
        }
    }

    fn scan_inner(&self) -> StoreResult<SalvageScan> {
        let database_path = self.source.join(DATABASE_FILE);
        let mut report = SalvageReport::default();
        let opened = match self.open(&database_path, &mut report.database) {
            Some(opened) => opened,
            None => {
                report.finish_categories(SEED_TABLES, &super::report::SalvageCategory::ALL);
                return Ok(SalvageScan {
                    report,
                    repaired_copy: None,
                });
            }
        };
        let repaired_copy = match &opened {
            OpenDatabase::Repaired(_) => Some(self.work.join(DATABASE_FILE)),
            OpenDatabase::ReadOnly(_) => None,
        };
        if !report.database.another_version {
            let context = opened.load_context();
            for seed in SEED_TABLES {
                let table = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    scan_table(&opened, &context, seed)
                })) {
                    Ok(table) => table,
                    Err(_) => {
                        tracing::warn!(
                            table = seed.name,
                            "salvage: a table scan stopped unexpectedly"
                        );
                        super::report::TableReport {
                            name: seed.name.to_owned(),
                            damaged: 1,
                            truncated: true,
                            ..Default::default()
                        }
                    }
                };
                report.tables.insert(seed.name.to_owned(), table);
            }
        }
        report.finish_categories(SEED_TABLES, &super::report::SalvageCategory::ALL);
        Ok(SalvageScan {
            report,
            repaired_copy,
        })
    }

    /// Copies `hub.redb` into `salvage-work/` for import, and answers the copy's path. The copy
    /// is opened once read-write, so redb repairs an unclean original exactly as the scan does;
    /// an import retried after its work folder was cleaned therefore still reads repaired data
    /// rather than the raw file. An already repaired copy is reused. Free disk space is checked
    /// first.
    pub fn database_copy(&self) -> StoreResult<PathBuf> {
        let source = self.source.join(DATABASE_FILE);
        let target = self.work.join(DATABASE_FILE);
        if target.is_file() {
            return Ok(target);
        }
        let length = fs::metadata(&source)?.len();
        fs::create_dir_all(&self.work)?;
        let free = free_space(&self.work)?;
        if free < length.saturating_add(COPY_HEADROOM_BYTES) {
            return Err(StoreError::Corrupt(
                "not enough free disk space to copy the old store",
            ));
        }
        fs::copy(&source, &target)?;
        sync_file(&target)?;
        drop(
            redb::Database::open(&target).map_err(|source| StoreError::DatabaseOpen {
                path: target.clone(),
                source,
            })?,
        );
        sync_file(&target)?;
        Ok(target)
    }

    fn open(&self, database_path: &Path, report: &mut DatabaseReport) -> Option<OpenDatabase> {
        match redb::ReadOnlyDatabase::open(database_path) {
            Ok(database) => {
                report.read_only = true;
                match read_stamp(&database) {
                    Ok(Some((version, min_reader)))
                        if crate::schema_init::is_shipped_schema_version(version)
                            && min_reader.is_none_or(|min| {
                                min <= crate::schema_init::CURRENT_SCHEMA_VERSION
                            }) =>
                    {
                        report.schema_version = Some(version);
                        Some(OpenDatabase::ReadOnly(database))
                    }
                    Ok(Some((version, _))) => {
                        report.schema_version = Some(version);
                        report.another_version = true;
                        None
                    }
                    Ok(None) | Err(_) => {
                        report.unreadable = true;
                        report.detail =
                            Some("the old database has no readable schema stamp".to_owned());
                        None
                    }
                }
            }
            Err(DatabaseError::RepairAborted) => self.repair_on_copy(report),
            Err(_) => self.repair_on_copy(report),
        }
    }

    fn repair_on_copy(&self, report: &mut DatabaseReport) -> Option<OpenDatabase> {
        let copy = match self.database_copy() {
            Ok(copy) => copy,
            Err(error) => {
                report.unreadable = true;
                report.detail = Some(format!("the old database could not be copied: {error}"));
                return None;
            }
        };
        match redb::Database::open(&copy) {
            Ok(database) => {
                report.repaired_copy = true;
                match read_stamp(&database) {
                    Ok(Some((version, min_reader)))
                        if crate::schema_init::is_shipped_schema_version(version)
                            && min_reader.is_none_or(|min| {
                                min <= crate::schema_init::CURRENT_SCHEMA_VERSION
                            }) =>
                    {
                        report.schema_version = Some(version);
                        Some(OpenDatabase::Repaired(database))
                    }
                    Ok(Some((version, _))) => {
                        report.schema_version = Some(version);
                        report.another_version = true;
                        None
                    }
                    Ok(None) | Err(_) => {
                        report.unreadable = true;
                        report.detail =
                            Some("the old database has no readable schema stamp".to_owned());
                        None
                    }
                }
            }
            Err(_) => {
                report.unreadable = true;
                report.detail = Some("the old database does not open, even on a copy".to_owned());
                None
            }
        }
    }
}

/// The schema stamp, when the meta table and its version key decode. A missing meta table or key
/// is `None`, never an error.
fn read_stamp(database: &impl ReadableDatabase) -> StoreResult<Option<(u64, Option<u64>)>> {
    let read = database.begin_read()?;
    let meta = match read.open_table(schema::META) {
        Ok(meta) => meta,
        Err(TableError::TableDoesNotExist(_)) | Err(TableError::TableTypeMismatch { .. }) => {
            return Ok(None);
        }
        Err(error) => return Err(StoreError::from(error)),
    };
    let Some(version) = meta
        .get(schema::SCHEMA_VERSION_KEY)?
        .map(|value| value.value())
    else {
        return Ok(None);
    };
    let min_reader = meta.get(schema::MIN_READER_KEY)?.map(|value| value.value());
    Ok(Some((version, min_reader)))
}

fn scan_table(
    database: &OpenDatabase,
    context: &super::decoder::SeedContext,
    seed: &SeedTable,
) -> TableReport {
    let mut report = TableReport {
        name: seed.name.to_owned(),
        ..Default::default()
    };
    let read = match database.begin_read() {
        Ok(read) => read,
        Err(_) => {
            report.truncated = true;
            report.damaged = 1;
            return report;
        }
    };
    match seed.table {
        SeedTableKind::Bytes(definition) => {
            let table = match read.open_table(definition) {
                Ok(table) => table,
                Err(_) => {
                    report.not_found = true;
                    return report;
                }
            };
            scan_forward_bytes(&table, context, seed, &mut report);
            if report.truncated {
                let read = match database.begin_read() {
                    Ok(read) => read,
                    Err(_) => return report,
                };
                if let Ok(table) = read.open_table(definition) {
                    scan_reverse_bytes(&table, context, seed, &mut report);
                }
            }
        }
        SeedTableKind::U64(definition) => {
            let table = match read.open_table(definition) {
                Ok(table) => table,
                Err(_) => {
                    report.not_found = true;
                    return report;
                }
            };
            scan_forward_u64(&table, context, seed, &mut report);
            if report.truncated {
                let read = match database.begin_read() {
                    Ok(read) => read,
                    Err(_) => return report,
                };
                if let Ok(table) = read.open_table(definition) {
                    scan_reverse_u64(&table, context, seed, &mut report);
                }
            }
        }
    }
    report
}

fn budget_left(report: &TableReport, seed: &SeedTable) -> bool {
    report.read.saturating_add(report.damaged) < seed.max_rows && report.bytes < seed.max_bytes
}

fn count_row(
    report: &mut TableReport,
    seed: &SeedTable,
    key: &[u8],
    value_len: u64,
    decoded: bool,
) {
    report.bytes = report
        .bytes
        .saturating_add(u64::try_from(key.len()).unwrap_or(u64::MAX))
        .saturating_add(value_len);
    if decoded {
        report.read = report.read.saturating_add(1);
    } else {
        report.damaged = report.damaged.saturating_add(1);
    }
    if !budget_left(report, seed) {
        report.capped = true;
    }
}

fn decode_bytes(
    seed: &SeedTable,
    context: &super::decoder::SeedContext,
    key: &[u8],
    value: &[u8],
) -> bool {
    decode_row(context, seed.decoder, key, value)
}

pub(crate) fn decode_row(
    context: &super::decoder::SeedContext,
    decoder: SeedDecoder,
    key: &[u8],
    value: &[u8],
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::decoder::verify(decoder, context, key, value)
    }))
    .unwrap_or(false)
}

fn scan_forward_bytes<T>(
    table: &T,
    context: &super::decoder::SeedContext,
    seed: &SeedTable,
    report: &mut TableReport,
) where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut rows = match table.iter() {
        Ok(rows) => rows,
        Err(_) => {
            report.truncated = true;
            report.damaged = report.damaged.saturating_add(1);
            return;
        }
    };
    loop {
        if !budget_left(report, seed) {
            report.capped = true;
            break;
        }
        match rows.next() {
            Some(Ok(row)) => {
                let (key, value) = row;
                let value_len = u64::try_from(value.value().len()).unwrap_or(u64::MAX);
                let decoded = decode_bytes(seed, context, key.value(), value.value());
                count_row(report, seed, key.value(), value_len, decoded);
            }
            Some(Err(_)) => {
                report.truncated = true;
                report.damaged = report.damaged.saturating_add(1);
                break;
            }
            None => break,
        }
    }
}

fn scan_reverse_bytes<T>(
    table: &T,
    context: &super::decoder::SeedContext,
    seed: &SeedTable,
    report: &mut TableReport,
) where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let rows = match table.range::<&[u8]>(..) {
        Ok(rows) => rows,
        Err(_) => return,
    };
    for row in rows.rev() {
        if !budget_left(report, seed) {
            report.capped = true;
            break;
        }
        match row {
            Ok(row) => {
                let (key, value) = row;
                let value_len = u64::try_from(value.value().len()).unwrap_or(u64::MAX);
                let decoded = decode_bytes(seed, context, key.value(), value.value());
                count_row(report, seed, key.value(), value_len, decoded);
            }
            Err(_) => break,
        }
    }
}

fn scan_forward_u64<T>(
    table: &T,
    context: &super::decoder::SeedContext,
    seed: &SeedTable,
    report: &mut TableReport,
) where
    T: ReadableTable<&'static [u8], u64>,
{
    let mut rows = match table.iter() {
        Ok(rows) => rows,
        Err(_) => {
            report.truncated = true;
            report.damaged = report.damaged.saturating_add(1);
            return;
        }
    };
    loop {
        if !budget_left(report, seed) {
            report.capped = true;
            break;
        }
        match rows.next() {
            Some(Ok(row)) => {
                let (key, value) = row;
                let decoded = decode_row(
                    context,
                    seed.decoder,
                    key.value(),
                    &value.value().to_be_bytes(),
                );
                count_row(report, seed, key.value(), 8, decoded);
            }
            Some(Err(_)) => {
                report.truncated = true;
                report.damaged = report.damaged.saturating_add(1);
                break;
            }
            None => break,
        }
    }
}

fn scan_reverse_u64<T>(
    table: &T,
    context: &super::decoder::SeedContext,
    seed: &SeedTable,
    report: &mut TableReport,
) where
    T: ReadableTable<&'static [u8], u64>,
{
    let rows = match table.range::<&[u8]>(..) {
        Ok(rows) => rows,
        Err(_) => return,
    };
    for row in rows.rev() {
        if !budget_left(report, seed) {
            report.capped = true;
            break;
        }
        match row {
            Ok(row) => {
                let (key, value) = row;
                let decoded = decode_row(
                    context,
                    seed.decoder,
                    key.value(),
                    &value.value().to_be_bytes(),
                );
                count_row(report, seed, key.value(), 8, decoded);
            }
            Err(_) => break,
        }
    }
}

/// Bytes available on the filesystem holding `path`.
#[cfg(windows)]
pub fn free_space(path: &Path) -> StoreResult<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut available = 0_u64;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path and `available` points to one u64.
    let ok =
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), None, None, Some(&mut available)) };
    if ok.is_err() {
        return Err(StoreError::Corrupt("cannot read free disk space"));
    }
    Ok(available)
}

/// Bytes available on the filesystem holding `path`.
#[cfg(unix)]
pub fn free_space(path: &Path) -> StoreResult<u64> {
    use std::ffi::CString;
    let path = CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| StoreError::Corrupt("salvage work path is not a C string"))?;
    // SAFETY: `path` is a valid NUL-terminated path and `stat` is a valid out pointer.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(StoreError::Corrupt("cannot read free disk space"));
    }
    // `f_bavail` and `f_frsize` are 32 bits on some unix targets and 64 on others.
    #[allow(clippy::useless_conversion)]
    let free = u64::from(stat.f_bavail).saturating_mul(u64::from(stat.f_frsize));
    Ok(free)
}

/// Bytes available on the filesystem holding `path`.
#[cfg(not(any(windows, unix)))]
pub fn free_space(_path: &Path) -> StoreResult<u64> {
    Ok(u64::MAX)
}

fn sync_file(path: &Path) -> StoreResult<()> {
    fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    Ok(())
}
