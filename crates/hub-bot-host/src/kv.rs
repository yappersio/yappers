//! A bot's key-value store (`kv_get`, `kv_set`, `kv_delete`, `kv_list`): its only place to keep
//! state, so a script never writes files of its own.
//!
//! - **Bounded:** keys are 1–128 bytes, a value at most 64 KiB serialized, the whole store at
//!   most 1 MiB (keys plus values); past it a write answers `quota`.
//! - **Sealed:** one document sealed under the account folder's data-at-rest key, beside the
//!   account's own store. A write marks it dirty; it reaches disk within [`FLUSH_EVERY`] (and on
//!   stop), so a burst of writes costs one rewrite, never one per write.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

pub const DOCUMENT: &str = "bot-kv";
pub const MAX_KEY_BYTES: usize = 128;
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_TOTAL_BYTES: usize = 1024 * 1024;
pub const MAX_LIST: usize = 200;
/// How long a write may wait in memory before it is sealed to disk.
pub const FLUSH_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub enum KvError {
    /// A key or value out of bounds.
    Invalid(&'static str),
    /// The store would pass its total.
    Quota,
}

struct State {
    entries: BTreeMap<String, Value>,
    bytes: usize,
    dirty: bool,
    flushed_at: Instant,
}

pub struct KvStore {
    dir: PathBuf,
    state: Mutex<State>,
}

fn entry_bytes(key: &str, value: &Value) -> usize {
    key.len() + serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

fn check_key(key: &str) -> Result<(), KvError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(KvError::Invalid("keys are 1-128 bytes"));
    }
    Ok(())
}

impl KvStore {
    /// Opens the store sealed in `dir`; an unreadable one starts empty.
    pub fn open(dir: &Path) -> Self {
        let entries: BTreeMap<String, Value> = hub_store::data_key::read_document(dir, DOCUMENT)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let bytes = entries.iter().map(|(k, v)| entry_bytes(k, v)).sum();
        Self {
            dir: dir.to_path_buf(),
            state: Mutex::new(State {
                entries,
                bytes,
                dirty: false,
                flushed_at: Instant::now(),
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, key: &str) -> Result<Option<Value>, KvError> {
        check_key(key)?;
        Ok(self.state().entries.get(key).cloned())
    }

    pub fn set(&self, key: &str, value: Value) -> Result<(), KvError> {
        check_key(key)?;
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
        if size > MAX_VALUE_BYTES {
            return Err(KvError::Invalid("a value is at most 64 KiB"));
        }
        let mut state = self.state();
        let old = state
            .entries
            .get(key)
            .map_or(0, |old| entry_bytes(key, old));
        let next = state.bytes - old + key.len() + size;
        if next > MAX_TOTAL_BYTES {
            return Err(KvError::Quota);
        }
        state.entries.insert(key.to_owned(), value);
        state.bytes = next;
        state.dirty = true;
        drop(state);
        self.flush_if_due();
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<bool, KvError> {
        check_key(key)?;
        let mut state = self.state();
        let Some(old) = state.entries.remove(key) else {
            return Ok(false);
        };
        state.bytes -= entry_bytes(key, &old);
        state.dirty = true;
        drop(state);
        self.flush_if_due();
        Ok(true)
    }

    /// Keys with `prefix`, after `after`, at most `limit` (≤ [`MAX_LIST`]); `next` when more follow.
    pub fn list(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> (Vec<String>, Option<String>) {
        let limit = limit.clamp(1, MAX_LIST);
        let state = self.state();
        let start = after.unwrap_or(prefix);
        let mut keys: Vec<String> = state
            .entries
            .range::<str, _>((std::ops::Bound::Included(start), std::ops::Bound::Unbounded))
            .map(|(key, _)| key)
            .filter(|key| Some(key.as_str()) != after)
            .take_while(|key| key.starts_with(prefix))
            .take(limit + 1)
            .cloned()
            .collect();
        let next = (keys.len() > limit).then(|| {
            keys.truncate(limit);
            keys.last().cloned().unwrap_or_default()
        });
        (keys, next)
    }

    /// The store's size: keys plus serialized values.
    pub fn bytes(&self) -> u64 {
        self.state().bytes as u64
    }

    /// Seals a dirty store when its last write is [`FLUSH_EVERY`] old.
    pub fn flush_if_due(&self) {
        let due = {
            let state = self.state();
            state.dirty && state.flushed_at.elapsed() >= FLUSH_EVERY
        };
        if due {
            let _ = self.flush();
        }
    }

    /// Seals the store now when it changed.
    pub fn flush(&self) -> std::io::Result<()> {
        let mut state = self.state();
        if !state.dirty {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&state.entries).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(&self.dir, DOCUMENT, &bytes)?;
        state.dirty = false;
        state.flushed_at = Instant::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_round_trip_through_the_sealed_document() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::open(dir.path());
        store
            .set("giveaway:1", json!({"entrants": ["aa", "bb"]}))
            .unwrap();
        store.set("count", json!(3)).unwrap();
        assert_eq!(store.get("count").unwrap(), Some(json!(3)));
        assert!(store.delete("count").unwrap());
        assert!(!store.delete("count").unwrap());
        store.flush().unwrap();
        let file = std::fs::read(dir.path().join(DOCUMENT)).unwrap();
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
        assert_eq!(reopened.bytes(), store.bytes());
    }

    #[test]
    fn bounds_and_quota_are_enforced() {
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
        assert!(store.bytes() <= MAX_TOTAL_BYTES as u64);
        // Replacing a value with a smaller one is allowed at the total.
        store.set("chunk0", json!("small")).unwrap();
        store.set("chunk17", json!(chunk)).unwrap();
        assert_eq!(store.set("chunk18", json!(chunk)), Err(KvError::Quota));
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
