//! Durable local contribution settings: what this device keeps and serves of
//! other people's encrypted files (test round 1, T38). A value of 0 means
//! never: no copies kept, no upload, no concurrent transfer. Copies are a
//! cache bounded by size and count alone (decision, 2026-10-24): none is
//! released by age.

use std::sync::{Mutex, MutexGuard, PoisonError};

use redb::{ReadableDatabase, ReadableTable};

use crate::{MAX_CONTENT_LEASES_PER_CONTENT, Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const POLICY_KEY: &str = "local";
const BODY_BYTES: usize = 36;
const CHECKSUM_BYTES: usize = 32;
const RECORD_BYTES: usize = BODY_BYTES + CHECKSUM_BYTES;
const CHECKSUM_CONTEXT: &str = "hub.content-resource-policy-store.v1";
/// bound: object -- the size of one item; nothing accumulates.
const DEFAULT_MAX_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const DEFAULT_MAX_UPLOAD_BYTES_PER_SECOND: u64 = 1024 * 1024;

/// The most disk the settings may give copies of other people's files: no
/// limit in practice, which the Settings page offers as "Unlimited". The
/// store's free-space budget still keeps the disk from filling. The largest
/// integer a JavaScript number holds exactly, so the page names it as is.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CONTENT_RESOURCE_DISK_BYTES: u64 = (1 << 53) - 1;
/// The highest upload rate the settings may set.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND: u64 = 16 * 1024 * 1024 * 1024;
/// The most copies of other people's files the settings may keep. With no
/// byte limit this alone bounds the copies' physical blob rows, their owner
/// and locator index rows and the files on disk, which every custody pass
/// and every Settings read scans in full.
///
/// bound: live -- bounded by live state; old copies or chains are dropped.
pub const MAX_CONTENT_RESOURCE_COPY_COUNT: u32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentResourceConditionPolicy {
    RequireAllowed,
    AllowUnknown,
    AllowConstrained,
}

impl ContentResourceConditionPolicy {
    const fn code(self) -> u8 {
        match self {
            Self::RequireAllowed => 1,
            Self::AllowUnknown => 2,
            Self::AllowConstrained => 3,
        }
    }

    fn from_code(code: u8) -> Result<Self, ContentResourcePolicyStoreError> {
        match code {
            1 => Ok(Self::RequireAllowed),
            2 => Ok(Self::AllowUnknown),
            3 => Ok(Self::AllowConstrained),
            _ => Err(ContentResourcePolicyStoreError::InvalidRecord),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentResourcePolicy {
    pub enabled: bool,
    pub paused: bool,
    pub max_disk_bytes: u64,
    pub max_content_count: u32,
    pub max_serve_concurrency: u16,
    pub max_upload_bytes_per_second: u64,
    pub network_condition: ContentResourceConditionPolicy,
    pub battery_condition: ContentResourceConditionPolicy,
}

impl ContentResourcePolicy {
    pub fn validate(&self) -> Result<(), ContentResourcePolicyStoreError> {
        if self.max_disk_bytes > MAX_CONTENT_RESOURCE_DISK_BYTES {
            return Err(ContentResourcePolicyStoreError::InvalidPolicy {
                field: "max_disk_bytes",
            });
        }
        if self.max_content_count > MAX_CONTENT_RESOURCE_COPY_COUNT {
            return Err(ContentResourcePolicyStoreError::InvalidPolicy {
                field: "max_content_count",
            });
        }
        if self.max_serve_concurrency > MAX_CONTENT_LEASES_PER_CONTENT as u16 {
            return Err(ContentResourcePolicyStoreError::InvalidPolicy {
                field: "max_serve_concurrency",
            });
        }
        if self.max_upload_bytes_per_second > MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND {
            return Err(ContentResourcePolicyStoreError::InvalidPolicy {
                field: "max_upload_bytes_per_second",
            });
        }
        Ok(())
    }
}

/// The contribution settings a device starts with (decision, 2026-09-29: "on,
/// with sensible limits"): resharing on, 2 GiB and 10,000 files for
/// copies of others' files, two concurrent uploads at 1 MiB/s, paused on a
/// metered network or on battery.
impl Default for ContentResourcePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            max_disk_bytes: DEFAULT_MAX_DISK_BYTES,
            max_content_count: MAX_CONTENT_RESOURCE_COPY_COUNT,
            max_serve_concurrency: 2,
            max_upload_bytes_per_second: DEFAULT_MAX_UPLOAD_BYTES_PER_SECOND,
            network_condition: ContentResourceConditionPolicy::AllowUnknown,
            battery_condition: ContentResourceConditionPolicy::AllowUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentResourcePolicyRecord {
    pub revision: u64,
    pub policy: ContentResourcePolicy,
}

/// The settings as last read or saved, so serving reads them from memory. Each save and the
/// repair keep it in step with the stored row; only [`ContentResourcePolicyRepository`] and the
/// repair write that row.
#[derive(Default)]
pub(crate) struct ContentResourcePolicyCache(Mutex<CachedPolicy>);

#[derive(Default)]
struct CachedPolicy {
    record: Option<ContentResourcePolicyRecord>,
    /// Counts the times the record was forgotten, so a read begun before one is not kept.
    forgotten: u64,
    /// The times the settings were read from the disk.
    #[cfg(any(test, feature = "test-support"))]
    disk_reads: u64,
}

impl ContentResourcePolicyCache {
    fn state(&self) -> MutexGuard<'_, CachedPolicy> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The stored row may have changed in a way no save tells: the next read loads it.
    pub(crate) fn forget(&self) {
        let mut cached = self.state();
        cached.record = None;
        cached.forgotten += 1;
    }
}

pub struct ContentResourcePolicyRepository<'store> {
    store: &'store Store,
}

impl<'store> ContentResourcePolicyRepository<'store> {
    const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// The settings in memory, `None` until [`Self::get`] first read them: never the disk.
    #[must_use]
    pub fn cached(&self) -> Option<ContentResourcePolicyRecord> {
        self.store.content_resource_policy_cache.state().record
    }

    /// How often the settings were read from the disk.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn disk_reads(&self) -> u64 {
        self.store.content_resource_policy_cache.state().disk_reads
    }

    /// The settings, read from the disk only when they are not in memory. A row that does not
    /// decode is an error each time.
    pub fn get(&self) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyStoreError> {
        let cache = &self.store.content_resource_policy_cache;
        let forgotten = {
            let cached = cache.state();
            if let Some(record) = cached.record {
                return Ok(record);
            }
            cached.forgotten
        };
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_RESOURCE_POLICY)?;
        let record = read_record(&table)?.unwrap_or_default();
        let mut cached = cache.state();
        #[cfg(any(test, feature = "test-support"))]
        {
            cached.disk_reads += 1;
        }
        if cached.forgotten == forgotten && cached.record.is_none() {
            cached.record = Some(record);
        }
        Ok(record)
    }

    pub fn replace(
        &self,
        expected_revision: u64,
        policy: ContentResourcePolicy,
    ) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyStoreError> {
        policy.validate()?;
        let mut write = self.store.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let mut table = write.open_table(schema::CONTENT_RESOURCE_POLICY)?;
        let current = read_record(&table)?;
        let actual_revision = current.map_or(0, |record| record.revision);
        if actual_revision != expected_revision {
            return Err(ContentResourcePolicyStoreError::Conflict {
                expected: expected_revision,
                actual: actual_revision,
            });
        }
        let revision = actual_revision
            .checked_add(1)
            .ok_or(ContentResourcePolicyStoreError::RevisionOverflow)?;
        let record = ContentResourcePolicyRecord { revision, policy };
        let encoded = encode(record);
        table.insert(POLICY_KEY, encoded.as_slice())?;
        drop(table);
        let cache = &self.store.content_resource_policy_cache;
        if let Err(error) = write.commit() {
            // Whether the save reached the disk is unknown.
            cache.forget();
            return Err(error.into());
        }
        // A save that committed after this one may already be in memory.
        let mut cached = cache.state();
        if cached
            .record
            .is_none_or(|current| current.revision < record.revision)
        {
            cached.record = Some(record);
        }
        Ok(record)
    }
}

impl Store {
    #[must_use]
    pub fn content_resource_policy(&self) -> ContentResourcePolicyRepository<'_> {
        ContentResourcePolicyRepository::new(self)
    }
}

fn read_record(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<Option<ContentResourcePolicyRecord>, ContentResourcePolicyStoreError> {
    let rows = table.len()?;
    if rows > 1 {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    let record = table
        .get(POLICY_KEY)?
        .map(|value| decode(value.value()))
        .transpose()?;
    if rows == u64::from(record.is_some()) {
        Ok(record)
    } else {
        Err(ContentResourcePolicyStoreError::InvalidRecord)
    }
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), ContentResourcePolicyStoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::CONTENT_RESOURCE_POLICY)?;
    read_record(&table).map(|_| ())
}

fn encode(record: ContentResourcePolicyRecord) -> [u8; RECORD_BYTES] {
    let mut encoded = [0_u8; RECORD_BYTES];
    encoded[0..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&record.revision.to_be_bytes());
    encoded[10] = u8::from(record.policy.enabled);
    encoded[11] = u8::from(record.policy.paused);
    encoded[12..20].copy_from_slice(&record.policy.max_disk_bytes.to_be_bytes());
    encoded[20..24].copy_from_slice(&record.policy.max_content_count.to_be_bytes());
    encoded[24..26].copy_from_slice(&record.policy.max_serve_concurrency.to_be_bytes());
    encoded[26..34].copy_from_slice(&record.policy.max_upload_bytes_per_second.to_be_bytes());
    encoded[34] = record.policy.network_condition.code();
    encoded[35] = record.policy.battery_condition.code();
    let checksum = blake3::derive_key(CHECKSUM_CONTEXT, &encoded[..BODY_BYTES]);
    encoded[BODY_BYTES..].copy_from_slice(&checksum);
    encoded
}

fn decode(bytes: &[u8]) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyStoreError> {
    if bytes.len() != RECORD_BYTES {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    if blake3::derive_key(CHECKSUM_CONTEXT, &bytes[..BODY_BYTES]).as_slice() != &bytes[BODY_BYTES..]
    {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    if u16::from_be_bytes(bytes[0..2].try_into().expect("version")) != VALUE_VERSION {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    let revision = u64::from_be_bytes(bytes[2..10].try_into().expect("revision"));
    if revision == 0 {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    let policy = ContentResourcePolicy {
        enabled: decode_bool(bytes[10])?,
        paused: decode_bool(bytes[11])?,
        max_disk_bytes: u64::from_be_bytes(bytes[12..20].try_into().expect("disk bytes")),
        max_content_count: u32::from_be_bytes(bytes[20..24].try_into().expect("content count")),
        max_serve_concurrency: u16::from_be_bytes(
            bytes[24..26].try_into().expect("serve concurrency"),
        ),
        max_upload_bytes_per_second: u64::from_be_bytes(
            bytes[26..34].try_into().expect("upload limit"),
        ),
        network_condition: ContentResourceConditionPolicy::from_code(bytes[34])?,
        battery_condition: ContentResourceConditionPolicy::from_code(bytes[35])?,
    };
    policy
        .validate()
        .map_err(|_| ContentResourcePolicyStoreError::InvalidRecord)?;
    Ok(ContentResourcePolicyRecord { revision, policy })
}

fn decode_bool(value: u8) -> Result<bool, ContentResourcePolicyStoreError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(ContentResourcePolicyStoreError::InvalidRecord),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentResourcePolicyStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("content resource policy field {field} exceeds its local content quota")]
    InvalidPolicy { field: &'static str },
    #[error("content resource policy record is invalid")]
    InvalidRecord,
    #[error("content resource policy revision conflict: expected {expected}, got {actual}")]
    Conflict { expected: u64, actual: u64 },
    #[error("content resource policy revision overflow")]
    RevisionOverflow,
}

store_error_from_redb!(ContentResourcePolicyStoreError);
