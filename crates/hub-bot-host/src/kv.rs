//! A bot's key-value store (`kv_get`, `kv_set`, `kv_delete`, `kv_list`): its only place to keep
//! state, so a script never writes files of its own.
//!
//! - **Bounded per entry:** keys are 1-128 bytes, a value at most 64 KiB serialized.
//! - **A total its operator sets:** [`DEFAULT_LIMIT`] (256 MiB) unless the server's default or
//!   the bot's own setting says otherwise (`unlimited` is bounded only by the disk). Past it, a
//!   write that would grow the store answers `quota`; one that shrinks it is always taken, so a
//!   lowered limit never locks a bot out of cleaning up.
//! - **Incremental:** one redb database per bot, each write its own transaction; the running
//!   total (keys plus serialized values) is kept in the same transaction, so a write costs its
//!   own entry, never a pass over the store, and the total survives a restart exactly.
//! - **Sealed:** the database's pages are encrypted under the account folder's data-at-rest key
//!   (ADR 0067), like the account's own store.
//! - **Never breaks the bot:** a write the disk refuses (full, damaged) answers
//!   [`KvError::Unwritable`], which the host reports as `quota`. A database that does not
//!   decode (damaged, or sealed under another key) is set aside as `bot-kv.redb.damaged-<ms>`,
//!   never deleted, and a fresh one starts. One that cannot open for any other reason (another
//!   host holds it: redb locks the file; an I/O error) is left alone: calls answer
//!   `Unwritable` and the open is tried again every [`REOPEN_EVERY`].
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use redb::{ReadableDatabase, ReadableTable, TableDefinition};

pub const DATABASE: &str = "bot-kv.redb";
pub const MAX_KEY_BYTES: usize = 128;
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// The total a bot keeps unless its operator sets another (`bot set --kv-limit`).
pub const DEFAULT_LIMIT: u64 = 256 * 1024 * 1024;
pub const MAX_LIST: usize = 200;
/// How often a store that could not open (another host holds it, an I/O error) tries again.
pub const REOPEN_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

const ENTRIES: TableDefinition<&str, &[u8]> = TableDefinition::new("entries");
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const TOTAL: &str = "total";
/// No limit: only the disk bounds the store.
const UNLIMITED: u64 = u64::MAX;

#[derive(Debug, PartialEq, Eq)]
pub enum KvError {
    /// A key or value out of bounds.
    Invalid(&'static str),
    /// The write would take the store past its limit.
    Quota,
    /// The disk refused the write (full or damaged), or the store could not open.
    Unwritable,
}

pub struct KvStore {
    dir: PathBuf,
    db: RwLock<Option<Arc<redb::Database>>>,
    /// When an open last failed; the next try waits [`REOPEN_EVERY`].
    failed_at: Mutex<Option<Instant>>,
    /// The total as last committed (the database's own record is the truth).
    total: AtomicU64,
    limit: AtomicU64,
}

fn entry_bytes(key: &str, value_bytes: usize) -> u64 {
    (key.len() + value_bytes) as u64
}

fn check_key(key: &str) -> Result<(), KvError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(KvError::Invalid("keys are 1-128 bytes"));
    }
    Ok(())
}

/// Why an open failed: the file does not decode, or something else (busy, I/O) that a later
/// try may not meet.
enum OpenError {
    Damaged(String),
    Unavailable(String),
}

impl From<redb::Error> for OpenError {
    fn from(error: redb::Error) -> Self {
        match error {
            redb::Error::Corrupted(_)
            | redb::Error::UpgradeRequired(_)
            | redb::Error::RepairAborted => Self::Damaged(error.to_string()),
            // redb reads a file that is not a database (or not under this key) as invalid
            // data; a busy file or a failing disk is any other I/O error.
            redb::Error::Io(ref io)
                if matches!(
                    io.kind(),
                    std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                Self::Damaged(error.to_string())
            }
            other => Self::Unavailable(other.to_string()),
        }
    }
}

fn redb_error(error: impl Into<redb::Error>) -> OpenError {
    OpenError::from(error.into())
}

fn try_open(path: &Path, key: &hub_crypto::DataAtRestKey) -> Result<redb::Database, OpenError> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| OpenError::Unavailable(e.to_string()))?;
    // redb's file backend underneath takes the file's lock: a second host gets
    // `DatabaseAlreadyOpen`, which is `Unavailable`, never `Damaged`.
    let backend = hub_crypto::data_at_rest::EncryptedFileBackend::new(
        file,
        key.sector_cipher(hub_crypto::DataPurpose::DbPages, DATABASE),
    )
    .map_err(redb_error)?;
    let db = redb::Builder::new()
        .create_with_backend(backend)
        .map_err(redb_error)?;
    let txn = db.begin_write().map_err(redb_error)?;
    txn.open_table(ENTRIES).map_err(redb_error)?;
    txn.open_table(META).map_err(redb_error)?;
    txn.commit().map_err(redb_error)?;
    Ok(db)
}

fn open_database(dir: &Path) -> Result<redb::Database, String> {
    let key = hub_store::data_key::for_data_dir(dir).map_err(|e| e.to_string())?;
    let path = dir.join(DATABASE);
    match try_open(&path, &key) {
        Ok(db) => Ok(db),
        Err(OpenError::Unavailable(error)) => Err(error),
        Err(OpenError::Damaged(error)) => {
            // Set the damaged store aside for its operator and start fresh, rather than never
            // start; nothing is deleted.
            let aside = dir.join(format!("{DATABASE}.damaged-{}", crate::events::now_ms()));
            tracing::warn!(%error, aside = %aside.display(),
                "a bot's key-value store is damaged; it is set aside and a fresh one starts");
            std::fs::rename(&path, &aside).map_err(|e| e.to_string())?;
            try_open(&path, &key).map_err(|error| match error {
                OpenError::Damaged(error) | OpenError::Unavailable(error) => error,
            })
        }
    }
}

fn read_total(db: &redb::Database) -> u64 {
    (|| {
        let txn = db.begin_read().ok()?;
        let meta = txn.open_table(META).ok()?;
        Some(meta.get(TOTAL).ok()??.value())
    })()
    .unwrap_or(0)
}

impl KvStore {
    /// Opens the store in `dir` with no limit set yet ([`Self::set_limit`]); a store that cannot
    /// open answers every call politely instead of failing the bot.
    pub fn open(dir: &Path) -> Self {
        let store = Self {
            dir: dir.to_path_buf(),
            db: RwLock::new(None),
            failed_at: Mutex::new(None),
            total: AtomicU64::new(0),
            limit: AtomicU64::new(DEFAULT_LIMIT),
        };
        let _ = store.db();
        store
    }

    /// The store's limit in bytes; `None` is unlimited.
    pub fn set_limit(&self, limit: Option<u64>) {
        self.limit
            .store(limit.unwrap_or(UNLIMITED), Ordering::Relaxed);
    }

    /// The limit in force; `None` is unlimited.
    pub fn limit(&self) -> Option<u64> {
        let limit = self.limit.load(Ordering::Relaxed);
        (limit != UNLIMITED).then_some(limit)
    }

    /// The open database, opening it when it is not yet (at most every [`REOPEN_EVERY`]).
    fn db(&self) -> Result<Arc<redb::Database>, KvError> {
        if let Some(db) = self
            .db
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return Ok(Arc::clone(db));
        }
        let mut failed_at = self
            .failed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut slot = self.db.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(db) = slot.as_ref() {
            return Ok(Arc::clone(db));
        }
        if failed_at.is_some_and(|at| at.elapsed() < REOPEN_EVERY) {
            return Err(KvError::Unwritable);
        }
        match open_database(&self.dir) {
            Ok(db) => {
                self.total.store(read_total(&db), Ordering::Relaxed);
                let db = Arc::new(db);
                *slot = Some(Arc::clone(&db));
                *failed_at = None;
                Ok(db)
            }
            Err(error) => {
                tracing::warn!(%error, "a bot's key-value store is unavailable for now");
                *failed_at = Some(Instant::now());
                Err(KvError::Unwritable)
            }
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<Value>, KvError> {
        check_key(key)?;
        let txn = self.db()?.begin_read().map_err(|_| KvError::Unwritable)?;
        let table = txn.open_table(ENTRIES).map_err(|_| KvError::Unwritable)?;
        let Some(stored) = table.get(key).map_err(|_| KvError::Unwritable)? else {
            return Ok(None);
        };
        Ok(serde_json::from_slice(stored.value()).ok())
    }

    pub fn set(&self, key: &str, value: Value) -> Result<(), KvError> {
        check_key(key)?;
        let bytes = serde_json::to_vec(&value).map_err(|_| KvError::Invalid("not JSON"))?;
        if bytes.len() > MAX_VALUE_BYTES {
            return Err(KvError::Invalid("a value is at most 64 KiB"));
        }
        let txn = self.db()?.begin_write().map_err(|_| KvError::Unwritable)?;
        let next = {
            let mut table = txn.open_table(ENTRIES).map_err(|_| KvError::Unwritable)?;
            let mut meta = txn.open_table(META).map_err(|_| KvError::Unwritable)?;
            let total = meta
                .get(TOTAL)
                .map_err(|_| KvError::Unwritable)?
                .map_or(0, |total| total.value());
            let old = table
                .get(key)
                .map_err(|_| KvError::Unwritable)?
                .map_or(0, |old| entry_bytes(key, old.value().len()));
            let next = total.saturating_sub(old) + entry_bytes(key, bytes.len());
            if next > total && next > self.limit.load(Ordering::Relaxed) {
                // Dropping the transaction aborts it.
                return Err(KvError::Quota);
            }
            table
                .insert(key, bytes.as_slice())
                .map_err(|_| KvError::Unwritable)?;
            meta.insert(TOTAL, next).map_err(|_| KvError::Unwritable)?;
            next
        };
        txn.commit().map_err(|_| KvError::Unwritable)?;
        self.total.store(next, Ordering::Relaxed);
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<bool, KvError> {
        check_key(key)?;
        let txn = self.db()?.begin_write().map_err(|_| KvError::Unwritable)?;
        let next = {
            let mut table = txn.open_table(ENTRIES).map_err(|_| KvError::Unwritable)?;
            let Some(old) = table
                .remove(key)
                .map_err(|_| KvError::Unwritable)?
                .map(|old| entry_bytes(key, old.value().len()))
            else {
                return Ok(false);
            };
            let mut meta = txn.open_table(META).map_err(|_| KvError::Unwritable)?;
            let total = meta
                .get(TOTAL)
                .map_err(|_| KvError::Unwritable)?
                .map_or(0, |total| total.value());
            let next = total.saturating_sub(old);
            meta.insert(TOTAL, next).map_err(|_| KvError::Unwritable)?;
            next
        };
        txn.commit().map_err(|_| KvError::Unwritable)?;
        self.total.store(next, Ordering::Relaxed);
        Ok(true)
    }

    /// Keys with `prefix`, after `after`, at most `limit` (≤ [`MAX_LIST`]); `next` when more
    /// follow. Reads only the page, never the whole store.
    pub fn list(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> (Vec<String>, Option<String>) {
        let limit = limit.clamp(1, MAX_LIST);
        let read = || -> Option<Vec<String>> {
            let txn = self.db().ok()?.begin_read().ok()?;
            let table = txn.open_table(ENTRIES).ok()?;
            let start = after.unwrap_or(prefix);
            let mut keys = Vec::new();
            for entry in table.range::<&str>(start..).ok()? {
                let (key, _) = entry.ok()?;
                let key = key.value();
                if Some(key) == after {
                    continue;
                }
                if !key.starts_with(prefix) || keys.len() > limit {
                    break;
                }
                keys.push(key.to_owned());
            }
            Some(keys)
        };
        let mut keys = read().unwrap_or_default();
        let next = (keys.len() > limit).then(|| {
            keys.truncate(limit);
            keys.last().cloned().unwrap_or_default()
        });
        (keys, next)
    }

    /// The store's size: keys plus serialized values.
    pub fn bytes(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_round_trip_and_survive_a_restart_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::open(dir.path());
        store
            .set("giveaway:1", json!({"entrants": ["aa", "bb"]}))
            .unwrap();
        store.set("count", json!(3)).unwrap();
        assert_eq!(store.get("count").unwrap(), Some(json!(3)));
        assert!(store.delete("count").unwrap());
        assert!(!store.delete("count").unwrap());
        let bytes = store.bytes();
        assert_eq!(
            bytes,
            entry_bytes("giveaway:1", br#"{"entrants":["aa","bb"]}"#.len())
        );
        drop(store);
        let file = std::fs::read(dir.path().join(DATABASE)).unwrap();
        assert!(
            !file.windows(8).any(|w| w == b"entrants"),
            "the file is sealed"
        );
        let reopened = KvStore::open(dir.path());
        assert_eq!(
            reopened.get("giveaway:1").unwrap(),
            Some(json!({"entrants": ["aa", "bb"]}))
        );
        assert_eq!(reopened.get("count").unwrap(), None);
        assert_eq!(reopened.bytes(), bytes, "the total survives a restart");
    }

    #[test]
    fn entry_bounds_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::open(dir.path());
        assert_eq!(
            store.set("", json!(1)),
            Err(KvError::Invalid("keys are 1-128 bytes"))
        );
        assert!(store.set(&"k".repeat(129), json!(1)).is_err());
        assert!(
            store
                .set("big", json!("x".repeat(MAX_VALUE_BYTES)))
                .is_err()
        );
        assert_eq!(store.limit(), Some(DEFAULT_LIMIT));
    }

    #[test]
    fn the_limit_is_enforced_raised_and_lifted() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::open(dir.path());
        store.set_limit(Some(1024 * 1024));
        let chunk = "y".repeat(60 * 1024);
        let mut stored = 0;
        loop {
            match store.set(&format!("chunk{stored}"), json!(chunk)) {
                Ok(()) => stored += 1,
                Err(KvError::Quota) => break,
                Err(other) => panic!("{other:?}"),
            }
        }
        assert_eq!(stored, 17);
        assert!(store.bytes() <= 1024 * 1024);
        // Replacing a value with a smaller one is taken at the limit, even below a lowered one.
        store.set_limit(Some(1024));
        store.set("chunk0", json!("small")).unwrap();
        assert!(store.delete("chunk1").unwrap());
        assert_eq!(store.set("chunk99", json!(chunk)), Err(KvError::Quota));
        // Raised, the store grows again; unlimited, past any old limit.
        store.set_limit(Some(4 * 1024 * 1024));
        for i in 17..40 {
            store.set(&format!("chunk{i}"), json!(chunk)).unwrap();
        }
        assert!(store.bytes() > 2 * 1024 * 1024);
        store.set_limit(None);
        assert_eq!(store.limit(), None);
        for i in 40..90 {
            store.set(&format!("chunk{i}"), json!(chunk)).unwrap();
        }
        assert!(store.bytes() > 4 * 1024 * 1024);
        let total = store.bytes();
        drop(store);
        assert_eq!(KvStore::open(dir.path()).bytes(), total);
    }

    #[test]
    fn a_damaged_database_is_set_aside_and_starts_fresh() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DATABASE), vec![7_u8; 9000]).unwrap();
        let store = KvStore::open(dir.path());
        assert_eq!(store.bytes(), 0);
        store.set("a", json!(1)).unwrap();
        assert_eq!(store.get("a").unwrap(), Some(json!(1)));
        let kept: Vec<Vec<u8>> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("bot-kv.redb.damaged")
            })
            .map(|entry| std::fs::read(entry.path()).unwrap())
            .collect();
        assert!(
            kept == vec![vec![7_u8; 9000]],
            "the damaged file is kept, never deleted"
        );
    }

    /// A store another host holds open is never taken as damaged: this one answers politely,
    /// the data stays, and it opens once the other lets go.
    #[test]
    fn a_store_held_by_another_host_is_left_alone_and_opened_later() {
        let dir = tempfile::tempdir().unwrap();
        let first = KvStore::open(dir.path());
        first.set("kept", json!("yes")).unwrap();
        let second = KvStore::open(dir.path());
        assert_eq!(second.get("kept"), Err(KvError::Unwritable));
        assert_eq!(second.set("x", json!(1)), Err(KvError::Unwritable));
        assert_eq!(first.get("kept").unwrap(), Some(json!("yes")));
        let total = first.bytes();
        drop(first);
        std::thread::sleep(REOPEN_EVERY + std::time::Duration::from_millis(100));
        assert_eq!(second.get("kept").unwrap(), Some(json!("yes")));
        assert_eq!(second.bytes(), total);
        assert!(
            !std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().contains("damaged")),
            "nothing was set aside"
        );
    }

    #[test]
    fn listing_pages_by_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::open(dir.path());
        for i in 0..5 {
            store.set(&format!("g:{i}"), json!(i)).unwrap();
        }
        store.set("h:0", json!(0)).unwrap();
        let (keys, next) = store.list("g:", None, 2);
        assert_eq!(keys, ["g:0", "g:1"]);
        let (keys, next) = store.list("g:", next.as_deref(), 2);
        assert_eq!(keys, ["g:2", "g:3"]);
        let (keys, next) = store.list("g:", next.as_deref(), 2);
        assert_eq!(keys, ["g:4"]);
        assert_eq!(next, None);
        assert_eq!(store.list("", None, 10).0.len(), 6);
    }
}
