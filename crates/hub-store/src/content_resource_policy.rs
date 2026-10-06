//! Durable local contribution settings: what this device keeps and serves of
//! other people's encrypted files (test round 1, T38). A value of 0 means
//! never: no copies kept, no upload, no concurrent transfer; a retention of 0
//! releases no copy by age alone.

use redb::{ReadableDatabase, ReadableTable};

use crate::{MAX_CONTENT_LEASES_PER_CONTENT, Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const POLICY_KEY: &str = "local";
const BODY_BYTES: usize = 44;
const CHECKSUM_BYTES: usize = 32;
const RECORD_BYTES: usize = BODY_BYTES + CHECKSUM_BYTES;
const CHECKSUM_CONTEXT: &str = "hub.content-resource-policy-store.v1";
const DEFAULT_MAX_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DEFAULT_MAX_UPLOAD_BYTES_PER_SECOND: u64 = 1024 * 1024;
const DEFAULT_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// The most disk the settings may give copies of other people's files, and
/// the highest upload rate they may set.
pub const MAX_CONTENT_RESOURCE_DISK_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// The most copies of other people's files the settings may keep.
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
    pub retention_ms: u64,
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
        if self.max_upload_bytes_per_second > MAX_CONTENT_RESOURCE_DISK_BYTES {
            return Err(ContentResourcePolicyStoreError::InvalidPolicy {
                field: "max_upload_bytes_per_second",
            });
        }
        Ok(())
    }
}

/// The contribution settings a device starts with (owner, 2026-09-29: "on,
/// with sensible limits"): resharing on, 2 GiB and 10,000 files for
/// copies of others' files, two concurrent uploads at 1 MiB/s, paused on a
/// metered network or on battery, and copies unused for 30 days released.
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
            retention_ms: DEFAULT_RETENTION_MS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentResourcePolicyRecord {
    pub revision: u64,
    pub policy: ContentResourcePolicy,
}

pub struct ContentResourcePolicyRepository<'store> {
    store: &'store Store,
}

impl<'store> ContentResourcePolicyRepository<'store> {
    const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(&self) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::CONTENT_RESOURCE_POLICY)
            .map_err(StoreError::from)?;
        Ok(read_record(&table)?.unwrap_or_default())
    }

    pub fn replace(
        &self,
        expected_revision: u64,
        policy: ContentResourcePolicy,
    ) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyStoreError> {
        policy.validate()?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let mut table = write
            .open_table(schema::CONTENT_RESOURCE_POLICY)
            .map_err(StoreError::from)?;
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
        table
            .insert(POLICY_KEY, encoded.as_slice())
            .map_err(StoreError::from)?;
        drop(table);
        write.commit().map_err(StoreError::from)?;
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
    let rows = table.len().map_err(StoreError::from)?;
    if rows > 1 {
        return Err(ContentResourcePolicyStoreError::InvalidRecord);
    }
    let record = table
        .get(POLICY_KEY)
        .map_err(StoreError::from)?
        .map(|value| decode(value.value()))
        .transpose()?;
    if rows == u64::from(record.is_some()) {
        Ok(record)
    } else {
        Err(ContentResourcePolicyStoreError::InvalidRecord)
    }
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), ContentResourcePolicyStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::CONTENT_RESOURCE_POLICY)
        .map_err(StoreError::from)?;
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
    encoded[36..44].copy_from_slice(&record.policy.retention_ms.to_be_bytes());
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
        retention_ms: u64::from_be_bytes(bytes[36..44].try_into().expect("retention")),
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
