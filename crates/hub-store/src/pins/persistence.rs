use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use super::*;

/// The `content_pin_usage` key of the pin rows' byte total.
pub(super) const PIN_USAGE_KEY: &str = "metadata_bytes";
const LEASE_CONTENT_KEY_BYTES: usize = 32 + 16;
const LEASE_EXPIRY_KEY_BYTES: usize = 8 + 16;
const LEASE_INDEX_VALUE: &[u8] = &[];
pub(crate) const PIN_DUE_KEY_BYTES: usize = 8 + 32;
const PIN_HASH_KEY_BYTES: usize = 32 + 32;
const PIN_INDEX_VALUE: &[u8] = &[];

#[cfg(test)]
thread_local! {
    /// Pin and lease rows this thread decoded, for the per-operation cost tests.
    pub(crate) static ROWS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one decoded row for the per-operation cost tests; nothing outside tests.
fn note_row_read() {
    #[cfg(test)]
    ROWS_READ.set(ROWS_READ.get() + 1);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredPinRecord {
    version: u16,
    revision: u64,
    content_id: ContentId,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    references: Vec<StoredPinReference>,
    retained_until_ms: u64,
    eligible_after_ms: Option<u64>,
    last_used_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredPinReference {
    owner_id: ContentPinOwnerId,
    reason: u8,
    created_at_ms: u64,
    expires_at_ms: Option<u64>,
    retain_until_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredLease {
    version: u16,
    content_id: ContentId,
    token: ContentLeaseToken,
    kind: u8,
    acquired_at_ms: u64,
    expires_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredQuarantine {
    version: u16,
    content_id: ContentId,
    hash: CiphertextBlobHash,
}

pub(crate) fn encode_pin(record: &ContentPinRecord) -> Result<Vec<u8>, ContentPinStoreError> {
    validate_pin(record)?;
    let stored = StoredPinRecord {
        version: PIN_VALUE_VERSION,
        revision: record.revision,
        content_id: record.content_id,
        hash: record.hash,
        ciphertext_bytes: record.ciphertext_bytes,
        references: record
            .references
            .iter()
            .map(|reference| StoredPinReference {
                owner_id: reference.owner_id,
                reason: reference.reason.code(),
                created_at_ms: reference.created_at_ms,
                expires_at_ms: reference.expires_at_ms,
                retain_until_ms: reference.retain_until_ms,
            })
            .collect(),
        retained_until_ms: record.retained_until_ms,
        eligible_after_ms: record.eligible_after_ms,
        last_used_at_ms: record.last_used_at_ms,
    };
    encode_checked(&stored, PIN_CHECKSUM_CONTEXT, MAX_PIN_RECORD_BYTES)
}

pub(crate) fn decode_pin(
    key: ContentId,
    bytes: &[u8],
) -> Result<ContentPinRecord, ContentPinStoreError> {
    note_row_read();
    let stored: StoredPinRecord =
        decode_checked(bytes, PIN_CHECKSUM_CONTEXT, MAX_PIN_RECORD_BYTES)?;
    if stored.version != PIN_VALUE_VERSION || stored.content_id != key {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let record = ContentPinRecord {
        revision: stored.revision,
        content_id: stored.content_id,
        hash: stored.hash,
        ciphertext_bytes: stored.ciphertext_bytes,
        references: stored
            .references
            .into_iter()
            .map(|reference| {
                Ok(ContentPinReference {
                    owner_id: reference.owner_id,
                    reason: ContentPinReason::from_code(reference.reason)?,
                    created_at_ms: reference.created_at_ms,
                    expires_at_ms: reference.expires_at_ms,
                    retain_until_ms: reference.retain_until_ms,
                })
            })
            .collect::<Result<_, ContentPinStoreError>>()?,
        retained_until_ms: stored.retained_until_ms,
        eligible_after_ms: stored.eligible_after_ms,
        last_used_at_ms: stored.last_used_at_ms,
    };
    validate_pin(&record)?;
    Ok(record)
}

pub(crate) fn encode_lease(lease: &ContentLease) -> Result<Vec<u8>, ContentPinStoreError> {
    validate_persisted_lease(lease)?;
    encode_checked(
        &StoredLease {
            version: LEASE_VALUE_VERSION,
            content_id: lease.content_id,
            token: lease.token,
            kind: lease.kind.code(),
            acquired_at_ms: lease.acquired_at_ms,
            expires_at_ms: lease.expires_at_ms,
        },
        LEASE_CHECKSUM_CONTEXT,
        MAX_LEASE_RECORD_BYTES,
    )
}

pub(crate) fn decode_lease(
    key: ContentLeaseToken,
    bytes: &[u8],
) -> Result<ContentLease, ContentPinStoreError> {
    note_row_read();
    let stored: StoredLease =
        decode_checked(bytes, LEASE_CHECKSUM_CONTEXT, MAX_LEASE_RECORD_BYTES)?;
    if stored.version != LEASE_VALUE_VERSION || stored.token != key {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let lease = ContentLease {
        content_id: stored.content_id,
        token: stored.token,
        kind: ContentLeaseKind::from_code(stored.kind)?,
        acquired_at_ms: stored.acquired_at_ms,
        expires_at_ms: stored.expires_at_ms,
    };
    validate_persisted_lease(&lease)?;
    Ok(lease)
}

pub(crate) fn encode_quarantine(
    content_id: ContentId,
    hash: CiphertextBlobHash,
) -> Result<Vec<u8>, ContentPinStoreError> {
    validate_binding(content_id, hash, 1)?;
    encode_checked(
        &StoredQuarantine {
            version: QUARANTINE_VALUE_VERSION,
            content_id,
            hash,
        },
        QUARANTINE_CHECKSUM_CONTEXT,
        MAX_QUARANTINE_RECORD_BYTES,
    )
}

pub(crate) fn decode_quarantine(
    key: ContentId,
    bytes: &[u8],
) -> Result<CiphertextBlobHash, ContentPinStoreError> {
    let stored: StoredQuarantine = decode_checked(
        bytes,
        QUARANTINE_CHECKSUM_CONTEXT,
        MAX_QUARANTINE_RECORD_BYTES,
    )?;
    if stored.version != QUARANTINE_VALUE_VERSION || stored.content_id != key {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    validate_binding(stored.content_id, stored.hash, 1)?;
    Ok(stored.hash)
}

fn encode_checked<T: Serialize>(
    value: &T,
    context: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ContentPinStoreError> {
    let mut bytes =
        postcard::to_allocvec(value).map_err(|_| ContentPinStoreError::InvalidRecord)?;
    if bytes.len().saturating_add(CHECKSUM_BYTES) > max_bytes {
        return Err(ContentPinStoreError::MetadataQuota);
    }
    bytes.extend_from_slice(&blake3::derive_key(context, &bytes));
    Ok(bytes)
}

fn decode_checked<T>(
    bytes: &[u8],
    context: &str,
    max_bytes: usize,
) -> Result<T, ContentPinStoreError>
where
    T: for<'de> Deserialize<'de> + Serialize,
{
    if bytes.len() <= CHECKSUM_BYTES || bytes.len() > max_bytes {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_BYTES);
    if blake3::derive_key(context, body).as_slice() != checksum {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let stored: T = postcard::from_bytes(body).map_err(|_| ContentPinStoreError::InvalidRecord)?;
    if postcard::to_allocvec(&stored).map_err(|_| ContentPinStoreError::InvalidRecord)? != body {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(stored)
}

pub(super) fn validate_binding(
    content_id: ContentId,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
) -> Result<(), ContentPinStoreError> {
    if content_id.as_bytes() == &[0; 32]
        || hash.as_bytes() == &[0; 32]
        || ciphertext_bytes == 0
        || ciphertext_bytes > CONTENT_MAX_CIPHERTEXT_BYTES
    {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(())
}

pub(super) fn validate_reference(
    reference: &ContentPinReference,
) -> Result<(), ContentPinStoreError> {
    if reference.owner_id.as_bytes() == &[0; 16]
        || reference.created_at_ms == 0
        || reference.retain_until_ms < reference.created_at_ms
        || reference
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= reference.created_at_ms)
    {
        return Err(ContentPinStoreError::InvalidReference);
    }
    Ok(())
}

fn validate_pin(record: &ContentPinRecord) -> Result<(), ContentPinStoreError> {
    validate_binding(record.content_id, record.hash, record.ciphertext_bytes)?;
    if record.revision == 0 || record.references.len() > MAX_CONTENT_PIN_REFERENCES {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let mut previous = None;
    for reference in &record.references {
        validate_reference(reference)?;
        if previous.is_some_and(|owner| owner >= reference.owner_id) {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        previous = Some(reference.owner_id);
    }
    if let Some(eligible_after_ms) = record.eligible_after_ms
        && (record.retained_until_ms > eligible_after_ms
            || record.references.iter().any(|reference| {
                reference
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > eligible_after_ms)
                    || reference.retain_until_ms > eligible_after_ms
            }))
    {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(())
}

pub(crate) fn validate_new_lease(
    token: ContentLeaseToken,
    now_ms: u64,
    expires_at_ms: u64,
) -> Result<(), ContentPinStoreError> {
    if token.as_bytes() == &[0; 16]
        || expires_at_ms <= now_ms
        || expires_at_ms
            > now_ms
                .checked_add(MAX_CONTENT_LEASE_TTL_MS)
                .ok_or(ContentPinStoreError::TimeOverflow)?
    {
        return Err(ContentPinStoreError::InvalidLease);
    }
    Ok(())
}

pub(crate) fn validate_persisted_lease(lease: &ContentLease) -> Result<(), ContentPinStoreError> {
    if lease.content_id.as_bytes() == &[0; 32]
        || lease.token.as_bytes() == &[0; 16]
        || lease.expires_at_ms <= lease.acquired_at_ms
        || lease.expires_at_ms - lease.acquired_at_ms > MAX_CONTENT_LEASE_TTL_MS
    {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(())
}

pub(crate) fn require_binding(
    record: &ContentPinRecord,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
) -> Result<(), ContentPinStoreError> {
    if record.hash != hash || record.ciphertext_bytes != ciphertext_bytes {
        return Err(ContentPinStoreError::BindingConflict);
    }
    Ok(())
}

pub(crate) fn has_live_reference(record: &ContentPinRecord, now_ms: u64) -> bool {
    record
        .references
        .iter()
        .any(|reference| reference.expires_at_ms.is_none_or(|expiry| expiry > now_ms))
}

pub(crate) fn require_monotonic_time(
    record: &ContentPinRecord,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    if now_ms < record.last_used_at_ms {
        return Err(ContentPinStoreError::TimeRegression);
    }
    Ok(())
}

/// The wall time a lease write stamps on `record`: `now_ms`, or the record's
/// last use when a concurrent write already committed a later reading. Lease
/// callers read the clock before redb orders their write (a serve's release
/// and heartbeat run outside the admission lock), so a strict check would
/// refuse a lease write that merely lost that race; recency still only moves
/// forward, as the pruned-lease re-arm keeps it.
pub(crate) fn lease_use_time(record: &ContentPinRecord, now_ms: u64) -> u64 {
    now_ms.max(record.last_used_at_ms)
}

pub(crate) fn arm_eligibility(
    record: &mut ContentPinRecord,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    arm_eligibility_with_floor(record, now_ms, 0)
}

pub(crate) fn arm_eligibility_with_floor(
    record: &mut ContentPinRecord,
    now_ms: u64,
    retain_floor_ms: u64,
) -> Result<(), ContentPinStoreError> {
    if record.eligible_after_ms.is_none() {
        let grace = now_ms
            .checked_add(CONTENT_GC_GRACE_MS)
            .ok_or(ContentPinStoreError::TimeOverflow)?;
        let retain_until = record
            .references
            .iter()
            .map(|reference| reference.retain_until_ms)
            .max()
            .unwrap_or(0);
        record.retained_until_ms = record.retained_until_ms.max(retain_floor_ms);
        record.eligible_after_ms = Some(grace.max(retain_until).max(record.retained_until_ms));
    }
    Ok(())
}

pub(crate) fn next_revision(revision: u64) -> Result<u64, ContentPinStoreError> {
    revision
        .checked_add(1)
        .ok_or(ContentPinStoreError::RevisionOverflow)
}

pub(crate) fn read_pin_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<Option<ContentPinRecord>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    table
        .get(content_id.as_bytes().as_slice())?
        .map(|value| decode_pin(content_id, value.value()))
        .transpose()
}

/// Writes the pin row and keeps the rows' byte total, checked against the
/// metadata quota without reading the other rows, and the row's refresh and
/// hash index rows (BE-02).
pub(crate) fn write_pin(
    write: &redb::WriteTransaction,
    record: &ContentPinRecord,
) -> Result<(), ContentPinStoreError> {
    let value = encode_pin(record)?;
    let mut table = write.open_table(schema::CONTENT_PINS)?;
    let (replaced_bytes, replaced) = match table.get(record.content_id.as_bytes().as_slice())? {
        // A row that does not decode leaves its index rows to the derived-rows audit.
        Some(existing) => (
            existing.value().len(),
            decode_pin(record.content_id, existing.value()).ok(),
        ),
        None => (0, None),
    };
    let mut usage = write.open_table(schema::CONTENT_PIN_USAGE)?;
    let total = pin_usage(&usage)?
        .saturating_sub(replaced_bytes as u64)
        .checked_add(value.len() as u64)
        .ok_or(ContentPinStoreError::MetadataQuota)?;
    if total > MAX_CONTENT_PIN_METADATA_BYTES_TOTAL as u64 {
        return Err(ContentPinStoreError::MetadataQuota);
    }
    table.insert(record.content_id.as_bytes().as_slice(), value.as_slice())?;
    usage.insert(PIN_USAGE_KEY, total)?;
    drop(usage);
    drop(table);
    index_pin(write, replaced.as_ref(), Some(record))
}

pub(crate) fn remove_pin(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_PINS)?;
    let (removed_bytes, removed) = match table.remove(content_id.as_bytes().as_slice())? {
        Some(removed) => (
            removed.value().len(),
            decode_pin(content_id, removed.value()).ok(),
        ),
        None => (0, None),
    };
    drop(table);
    if removed_bytes != 0 {
        let mut usage = write.open_table(schema::CONTENT_PIN_USAGE)?;
        let total = pin_usage(&usage)?.saturating_sub(removed_bytes as u64);
        usage.insert(PIN_USAGE_KEY, total)?;
    }
    index_pin(write, removed.as_ref(), None)?;
    remove_quarantine_marker(write, content_id)?;
    Ok(())
}

/// When an eligibility refresh first has work with `record` (BE-02): the
/// expiry of its earliest timed reference, 0 for a record without references
/// that is not armed yet, and never for any other. A refresh at `now_ms`
/// changes exactly the records due at or before it, less those a live lease
/// or a collection claim holds.
pub(crate) fn refresh_due_ms(record: &ContentPinRecord) -> Option<u64> {
    let earliest = record
        .references
        .iter()
        .filter_map(|reference| reference.expires_at_ms)
        .min();
    match earliest {
        Some(expires_at_ms) => Some(expires_at_ms),
        None if record.references.is_empty() && record.eligible_after_ms.is_none() => Some(0),
        None => None,
    }
}

pub(crate) fn pin_due_key(due_ms: u64, content_id: ContentId) -> [u8; PIN_DUE_KEY_BYTES] {
    let mut key = [0_u8; PIN_DUE_KEY_BYTES];
    key[..8].copy_from_slice(&due_ms.to_be_bytes());
    key[8..].copy_from_slice(content_id.as_bytes());
    key
}

/// The content id at the end of a refresh index key.
pub(crate) fn decode_pin_due_key(key: &[u8]) -> Result<(u64, ContentId), ContentPinStoreError> {
    if key.len() != PIN_DUE_KEY_BYTES {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let due_ms = u64::from_be_bytes(
        key[..8]
            .try_into()
            .map_err(|_| ContentPinStoreError::InvalidRecord)?,
    );
    Ok((due_ms, decode_content_key(&key[8..])?))
}

fn pin_hash_key(hash: CiphertextBlobHash, content_id: ContentId) -> [u8; PIN_HASH_KEY_BYTES] {
    let mut key = [0_u8; PIN_HASH_KEY_BYTES];
    key[..32].copy_from_slice(hash.as_bytes());
    key[32..].copy_from_slice(content_id.as_bytes());
    key
}

/// Moves a pin's refresh and hash index rows from what `old` needs to what
/// `new` needs, `None` for a row that is not there.
fn index_pin(
    write: &redb::WriteTransaction,
    old: Option<&ContentPinRecord>,
    new: Option<&ContentPinRecord>,
) -> Result<(), ContentPinStoreError> {
    let old_due = old.and_then(|record| refresh_due_ms(record).map(|due| (due, record.content_id)));
    let new_due = new.and_then(|record| refresh_due_ms(record).map(|due| (due, record.content_id)));
    if old_due != new_due {
        let mut due = write.open_table(schema::CONTENT_PIN_DUE)?;
        if let Some((due_ms, content_id)) = old_due {
            due.remove(pin_due_key(due_ms, content_id).as_slice())?;
        }
        if let Some((due_ms, content_id)) = new_due {
            due.insert(pin_due_key(due_ms, content_id).as_slice(), PIN_INDEX_VALUE)?;
        }
    }
    let old_hash = old.map(|record| (record.hash, record.content_id));
    let new_hash = new.map(|record| (record.hash, record.content_id));
    if old_hash != new_hash {
        let mut hashes = write.open_table(schema::CONTENT_PIN_HASHES)?;
        if let Some((hash, content_id)) = old_hash {
            hashes.remove(pin_hash_key(hash, content_id).as_slice())?;
        }
        if let Some((hash, content_id)) = new_hash {
            hashes.insert(pin_hash_key(hash, content_id).as_slice(), PIN_INDEX_VALUE)?;
        }
    }
    Ok(())
}

/// Every content id whose pin binds `hash`, read through the hash index: the
/// aliases one collected blob retires (BE-02).
pub(crate) fn content_ids_for_hash_in_write(
    write: &redb::WriteTransaction,
    hash: CiphertextBlobHash,
) -> Result<Vec<ContentId>, ContentPinStoreError> {
    let hashes = write.open_table(schema::CONTENT_PIN_HASHES)?;
    let start = pin_hash_key(hash, ContentId::from_bytes([0; 32]));
    let end = pin_hash_key(hash, ContentId::from_bytes([0xff; 32]));
    let mut content_ids = Vec::new();
    for row in hashes.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let key = key.value();
        if key.len() != PIN_HASH_KEY_BYTES {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        content_ids.push(decode_content_key(&key[32..])?);
    }
    Ok(content_ids)
}

fn pin_usage(usage: &impl ReadableTable<&'static str, u64>) -> Result<u64, ContentPinStoreError> {
    Ok(usage.get(PIN_USAGE_KEY)?.map_or(0, |total| total.value()))
}

pub(crate) fn read_quarantine_marker_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<Option<CiphertextBlobHash>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_QUARANTINES)?;
    table
        .get(content_id.as_bytes().as_slice())?
        .map(|value| decode_quarantine(content_id, value.value()))
        .transpose()
}

pub(crate) fn write_quarantine_marker(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    hash: CiphertextBlobHash,
) -> Result<(), ContentPinStoreError> {
    let value = encode_quarantine(content_id, hash)?;
    let mut table = write.open_table(schema::CONTENT_QUARANTINES)?;
    table.insert(content_id.as_bytes().as_slice(), value.as_slice())?;
    Ok(())
}

pub(crate) fn remove_quarantine_marker(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_QUARANTINES)?;
    table.remove(content_id.as_bytes().as_slice())?;
    Ok(())
}

pub(crate) fn read_lease_in_write(
    write: &redb::WriteTransaction,
    token: ContentLeaseToken,
) -> Result<Option<ContentLease>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_LEASES)?;
    table
        .get(token.as_bytes().as_slice())?
        .map(|value| decode_lease(token, value.value()))
        .transpose()
}

fn lease_content_key(
    content_id: ContentId,
    token: ContentLeaseToken,
) -> [u8; LEASE_CONTENT_KEY_BYTES] {
    let mut key = [0_u8; LEASE_CONTENT_KEY_BYTES];
    key[..32].copy_from_slice(content_id.as_bytes());
    key[32..].copy_from_slice(token.as_bytes());
    key
}

fn lease_expiry_key(expires_at_ms: u64, token: ContentLeaseToken) -> [u8; LEASE_EXPIRY_KEY_BYTES] {
    let mut key = [0_u8; LEASE_EXPIRY_KEY_BYTES];
    key[..8].copy_from_slice(&expires_at_ms.to_be_bytes());
    key[8..].copy_from_slice(token.as_bytes());
    key
}

/// The token at the end of a lease index key.
fn decode_lease_index_token(key: &[u8]) -> Result<ContentLeaseToken, ContentPinStoreError> {
    let token_at = key
        .len()
        .checked_sub(16)
        .ok_or(ContentPinStoreError::InvalidRecord)?;
    decode_lease_key(&key[token_at..])
}

/// Writes the lease row and its two index rows, replacing the index rows of
/// the lease it replaces.
pub(crate) fn write_lease(
    write: &redb::WriteTransaction,
    lease: &ContentLease,
) -> Result<(), ContentPinStoreError> {
    let value = encode_lease(lease)?;
    let mut table = write.open_table(schema::CONTENT_LEASES)?;
    let replaced = table
        .insert(lease.token.as_bytes().as_slice(), value.as_slice())?
        .map(|replaced| decode_lease(lease.token, replaced.value()))
        .transpose()?;
    drop(table);
    if let Some(replaced) = replaced {
        unindex_lease(write, &replaced)?;
    }
    let mut contents = write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    contents.insert(
        lease_content_key(lease.content_id, lease.token).as_slice(),
        LEASE_INDEX_VALUE,
    )?;
    let mut expiries = write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    expiries.insert(
        lease_expiry_key(lease.expires_at_ms, lease.token).as_slice(),
        LEASE_INDEX_VALUE,
    )?;
    Ok(())
}

/// Removes the lease row and its index rows; returns the removed lease.
pub(crate) fn remove_lease(
    write: &redb::WriteTransaction,
    token: ContentLeaseToken,
) -> Result<Option<ContentLease>, ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_LEASES)?;
    let removed = table
        .remove(token.as_bytes().as_slice())?
        .map(|removed| decode_lease(token, removed.value()))
        .transpose()?;
    drop(table);
    if let Some(removed) = removed.as_ref() {
        unindex_lease(write, removed)?;
    }
    Ok(removed)
}

fn unindex_lease(
    write: &redb::WriteTransaction,
    lease: &ContentLease,
) -> Result<(), ContentPinStoreError> {
    let mut contents = write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    contents.remove(lease_content_key(lease.content_id, lease.token).as_slice())?;
    let mut expiries = write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    expiries.remove(lease_expiry_key(lease.expires_at_ms, lease.token).as_slice())?;
    Ok(())
}

/// Every lease row of one content, expired ones included, read through the
/// content index.
pub(crate) fn content_leases(
    leases: &impl ReadableTable<&'static [u8], &'static [u8]>,
    contents: &impl ReadableTable<&'static [u8], &'static [u8]>,
    content_id: ContentId,
) -> Result<Vec<ContentLease>, ContentPinStoreError> {
    let start = lease_content_key(content_id, ContentLeaseToken::from_bytes([0; 16]));
    let end = lease_content_key(content_id, ContentLeaseToken::from_bytes([0xff; 16]));
    let mut found = Vec::new();
    for row in contents.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let token = decode_lease_index_token(key.value())?;
        let value = leases
            .get(token.as_bytes().as_slice())?
            .ok_or(ContentPinStoreError::InvalidRecord)?;
        let lease = decode_lease(token, value.value())?;
        if lease.content_id != content_id {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        found.push(lease);
    }
    Ok(found)
}

/// Every lease row that has not expired at `now_ms`, read through the expiry
/// index: the leases operations in flight hold, never the expired rest.
pub(crate) fn unexpired_leases(
    leases: &impl ReadableTable<&'static [u8], &'static [u8]>,
    expiries: &impl ReadableTable<&'static [u8], &'static [u8]>,
    now_ms: u64,
) -> Result<Vec<ContentLease>, ContentPinStoreError> {
    let Some(first_live_ms) = now_ms.checked_add(1) else {
        return Ok(Vec::new());
    };
    let start = lease_expiry_key(first_live_ms, ContentLeaseToken::from_bytes([0; 16]));
    let end = [0xff_u8; LEASE_EXPIRY_KEY_BYTES];
    let mut found = Vec::new();
    for row in expiries.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let token = decode_lease_index_token(key.value())?;
        let value = leases
            .get(token.as_bytes().as_slice())?
            .ok_or(ContentPinStoreError::InvalidRecord)?;
        found.push(decode_lease(token, value.value())?);
    }
    Ok(found)
}

pub(crate) fn active_leases_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<Vec<ContentLease>, ContentPinStoreError> {
    let leases = write.open_table(schema::CONTENT_LEASES)?;
    let contents = write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    let mut active = content_leases(&leases, &contents, content_id)?;
    active.retain(|lease| lease.expires_at_ms > now_ms);
    if active.len() > MAX_CONTENT_LEASES_PER_CONTENT {
        return Err(ContentPinStoreError::LeaseQuota);
    }
    Ok(active)
}

pub(crate) fn active_lease_count_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<usize, ContentPinStoreError> {
    Ok(active_leases_in_write(write, content_id, now_ms)?.len())
}

/// Removes the leases expired at `now_ms`, read through the expiry index, and
/// returns the content they held.
pub(crate) fn prune_expired_leases_in_write(
    write: &redb::WriteTransaction,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let expiries = write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    let start = [0_u8; LEASE_EXPIRY_KEY_BYTES];
    let end = lease_expiry_key(now_ms, ContentLeaseToken::from_bytes([0xff; 16]));
    let mut expired = Vec::new();
    for row in expiries.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        expired.push(decode_lease_index_token(key.value())?);
    }
    drop(expiries);
    let mut affected = BTreeSet::new();
    for token in expired {
        let lease = remove_lease(write, token)?.ok_or(ContentPinStoreError::InvalidRecord)?;
        affected.insert(lease.content_id);
    }
    Ok(affected)
}

pub(crate) fn rearm_pruned_content_in_write(
    write: &redb::WriteTransaction,
    affected: &BTreeSet<ContentId>,
    excluded: Option<ContentId>,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    for content_id in affected {
        if Some(*content_id) == excluded {
            continue;
        }
        let Some(mut record) = read_pin_in_write(write, *content_id)? else {
            return Err(ContentPinStoreError::InvalidRecord);
        };
        if crate::physical_blobs::transaction::read_claim_in_write(
            write,
            super::physical_key(record.hash),
        )?
        .is_some()
        {
            continue;
        }
        let effective_now_ms = now_ms.max(record.last_used_at_ms);
        if !has_live_reference(&record, effective_now_ms)
            && active_lease_count_in_write(write, *content_id, lease_now_ms)? == 0
        {
            super::remove_physical_content_owner(
                write,
                &record,
                effective_now_ms,
                lease_now_ms,
                false,
            )?;
            record.revision = next_revision(record.revision)?;
            record.last_used_at_ms = effective_now_ms;
            arm_eligibility(&mut record, effective_now_ms)?;
            write_pin(write, &record)?;
        }
    }
    Ok(())
}

/// Drops every lease the previous process left and arms the content only
/// those leases held. A lease row that does not decode is dropped too, and
/// then every unreferenced content not yet armed is armed, since its content
/// is unknown. Returns how many such rows were dropped.
pub(crate) fn recover_process_leases(
    database: &redb::Database,
    now_ms: u64,
) -> Result<usize, ContentPinStoreError> {
    let write = database.begin_write()?;
    let table = write.open_table(schema::CONTENT_LEASES)?;
    let mut rows = Vec::new();
    let mut affected = BTreeSet::new();
    let mut undecodable = 0_usize;
    for row in table.iter()? {
        let (key, value) = row?;
        match decode_lease_key(key.value()).and_then(|token| decode_lease(token, value.value())) {
            Ok(lease) => {
                affected.insert(lease.content_id);
            }
            Err(_) => undecodable += 1,
        }
        rows.push(key.value().to_vec());
    }
    drop(table);
    let mut table = write.open_table(schema::CONTENT_LEASES)?;
    for row in rows {
        table.remove(row.as_slice())?;
    }
    drop(table);
    write
        .open_table(schema::CONTENT_LEASE_CONTENTS)?
        .retain(|_, _| false)?;
    write
        .open_table(schema::CONTENT_LEASE_EXPIRIES)?
        .retain(|_, _| false)?;
    if undecodable != 0 {
        let pins = write.open_table(schema::CONTENT_PINS)?;
        for row in pins.iter()? {
            let (key, value) = row?;
            let content_id = decode_content_key(key.value())?;
            if decode_pin(content_id, value.value())?
                .eligible_after_ms
                .is_none()
            {
                affected.insert(content_id);
            }
        }
    }
    rearm_pruned_content_in_write(&write, &affected, None, now_ms, 0)?;
    write.commit()?;
    Ok(undecodable)
}

pub(crate) fn enforce_orphan_quarantine_quota(
    write: &redb::WriteTransaction,
    requested: u64,
) -> Result<(), ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    let quarantines = read_quarantines_in_write(write)?;
    if quarantines.len() >= CONTENT_QUARANTINE_RECORD_RESERVE {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut total = requested;
    for row in table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        if !quarantines.contains_key(&content_id) {
            continue;
        }
        let record = decode_pin(content_id, value.value())?;
        total = total
            .checked_add(record.ciphertext_bytes)
            .ok_or(ContentPinStoreError::ByteQuota)?;
        if total > MAX_CONTENT_QUARANTINE_CIPHERTEXT_BYTES_TOTAL {
            return Err(ContentPinStoreError::ByteQuota);
        }
    }
    Ok(())
}

fn read_quarantines_in_write(
    write: &redb::WriteTransaction,
) -> Result<BTreeMap<ContentId, CiphertextBlobHash>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_QUARANTINES)?;
    let mut quarantines = BTreeMap::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        quarantines.insert(content_id, decode_quarantine(content_id, value.value())?);
    }
    if quarantines.len() > CONTENT_QUARANTINE_RECORD_RESERVE {
        return Err(ContentPinStoreError::RecordQuota);
    }
    Ok(quarantines)
}

pub(crate) fn decode_content_key(key: &[u8]) -> Result<ContentId, ContentPinStoreError> {
    let bytes: [u8; 32] = key
        .try_into()
        .map_err(|_| ContentPinStoreError::InvalidRecord)?;
    let content_id = ContentId::from_bytes(bytes);
    if content_id.as_bytes() == &[0; 32] {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(content_id)
}

pub(crate) fn decode_lease_key(key: &[u8]) -> Result<ContentLeaseToken, ContentPinStoreError> {
    let bytes: [u8; 16] = key
        .try_into()
        .map_err(|_| ContentPinStoreError::InvalidRecord)?;
    let token = ContentLeaseToken::from_bytes(bytes);
    if token.as_bytes() == &[0; 16] {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(token)
}

/// Checks that the rows agree with each other and with the physical owners.
/// The number of pins is not capped (R-STORE-2).
pub(crate) fn audit(database: &redb::Database) -> Result<(), ContentPinStoreError> {
    let read = database.begin_read()?;
    let pins = read.open_table(schema::CONTENT_PINS)?;
    let mut records = BTreeMap::new();
    for row in pins.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        let record = decode_pin(content_id, value.value())?;
        records.insert(content_id, record);
    }

    let quarantine_table = read.open_table(schema::CONTENT_QUARANTINES)?;
    if quarantine_table.len()?
        > u64::try_from(CONTENT_QUARANTINE_RECORD_RESERVE).unwrap_or(u64::MAX)
    {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut quarantines = BTreeSet::new();
    for row in quarantine_table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        let hash = decode_quarantine(content_id, value.value())?;
        let record = records
            .get(&content_id)
            .ok_or(ContentPinStoreError::InvalidRecord)?;
        if record.hash != hash
            || !record.references.is_empty()
            || record.eligible_after_ms.is_none()
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        quarantines.insert(content_id);
    }
    let mut physical_owners = BTreeMap::new();
    for (content_id, key, exact_bytes) in
        crate::physical_blobs::transaction::content_owner_bindings_in_read(&read)?
    {
        if physical_owners
            .insert(content_id, (key, exact_bytes))
            .is_some()
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
    }
    for record in records.values() {
        let owner = physical_owners.remove(&record.content_id);
        if record.references.is_empty() {
            if owner.is_some() {
                return Err(ContentPinStoreError::InvalidRecord);
            }
        } else if owner
            != Some((
                crate::PhysicalBlobKey::from_bytes(*record.hash.as_bytes()),
                record.ciphertext_bytes,
            ))
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
    }
    if !physical_owners.is_empty() {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let mut quarantine_bytes = 0_u64;
    for record in records.values() {
        if quarantines.contains(&record.content_id) {
            quarantine_bytes = quarantine_bytes
                .checked_add(record.ciphertext_bytes)
                .ok_or(ContentPinStoreError::ByteQuota)?;
            if quarantine_bytes > MAX_CONTENT_QUARANTINE_CIPHERTEXT_BYTES_TOTAL {
                return Err(ContentPinStoreError::ByteQuota);
            }
        }
    }

    let leases = read.open_table(schema::CONTENT_LEASES)?;
    if leases.len()? > u64::try_from(MAX_CONTENT_LEASE_RECORDS).unwrap_or(u64::MAX) {
        return Err(ContentPinStoreError::LeaseQuota);
    }
    let mut lease_counts = BTreeMap::<ContentId, usize>::new();
    for row in leases.iter()? {
        let (key, value) = row?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if !records.contains_key(&lease.content_id) {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        let count = lease_counts.entry(lease.content_id).or_default();
        *count = count
            .checked_add(1)
            .ok_or(ContentPinStoreError::LeaseQuota)?;
        if *count > MAX_CONTENT_LEASES_PER_CONTENT {
            return Err(ContentPinStoreError::LeaseQuota);
        }
    }

    Ok(())
}

/// Schema 87 and the derived-rows repair: the pin rows' byte total and both
/// lease indexes, from the rows. The total counts every pin row as stored; a
/// lease row that does not decode gets no index rows (the open drops it).
pub(crate) fn fill_derived_rows(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let total = stored_pin_bytes(&write.open_table(schema::CONTENT_PINS)?)?;
    write
        .open_table(schema::CONTENT_PIN_USAGE)?
        .insert(PIN_USAGE_KEY, total)?;
    let leases = write.open_table(schema::CONTENT_LEASES)?;
    let mut contents = write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    let mut expiries = write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    for row in leases.iter()? {
        let (key, value) = row?;
        let Some(lease) = decodable_lease(key.value(), value.value()) else {
            continue;
        };
        contents.insert(
            lease_content_key(lease.content_id, lease.token).as_slice(),
            LEASE_INDEX_VALUE,
        )?;
        expiries.insert(
            lease_expiry_key(lease.expires_at_ms, lease.token).as_slice(),
            LEASE_INDEX_VALUE,
        )?;
    }
    Ok(())
}

/// Schema 124 and the derived-rows repair (BE-02): each pin's refresh and hash
/// index rows, from the pin rows. A pin row that does not decode gets none; the
/// pins' own audit reports it.
pub(crate) fn fill_pin_index_rows(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let pins = write.open_table(schema::CONTENT_PINS)?;
    let mut due = write.open_table(schema::CONTENT_PIN_DUE)?;
    let mut hashes = write.open_table(schema::CONTENT_PIN_HASHES)?;
    for row in pins.iter()? {
        let (key, value) = row?;
        let Some(record) = decode_content_key(key.value())
            .and_then(|content_id| decode_pin(content_id, value.value()))
            .ok()
        else {
            continue;
        };
        if let Some(due_ms) = refresh_due_ms(&record) {
            due.insert(
                pin_due_key(due_ms, record.content_id).as_slice(),
                PIN_INDEX_VALUE,
            )?;
        }
        hashes.insert(
            pin_hash_key(record.hash, record.content_id).as_slice(),
            PIN_INDEX_VALUE,
        )?;
    }
    Ok(())
}

/// Repair of the derived-rows audit: drops the byte total, the lease indexes
/// and the pin indexes and derives them again.
pub(crate) fn rebuild_derived_rows(store: &Store) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    write.delete_table(schema::CONTENT_PIN_USAGE)?;
    write.delete_table(schema::CONTENT_LEASE_CONTENTS)?;
    write.delete_table(schema::CONTENT_LEASE_EXPIRIES)?;
    write.delete_table(schema::CONTENT_PIN_DUE)?;
    write.delete_table(schema::CONTENT_PIN_HASHES)?;
    fill_derived_rows(&write)?;
    fill_pin_index_rows(&write)?;
    write.commit()?;
    Ok(())
}

/// Checks the byte total against the pin rows, that the lease indexes hold
/// exactly the two rows of every lease row that decodes, and that the pin
/// indexes hold exactly the rows of every pin row that decodes.
pub(crate) fn audit_derived_rows(database: &redb::Database) -> Result<(), ContentPinStoreError> {
    let read = database.begin_read()?;
    let total = stored_pin_bytes(&read.open_table(schema::CONTENT_PINS)?)?;
    if pin_usage(&read.open_table(schema::CONTENT_PIN_USAGE)?)? != total {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let leases = read.open_table(schema::CONTENT_LEASES)?;
    let contents = read.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    let expiries = read.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    let mut indexed = 0_u64;
    for row in leases.iter()? {
        let (key, value) = row?;
        let Some(lease) = decodable_lease(key.value(), value.value()) else {
            continue;
        };
        indexed += 1;
        let content_key = lease_content_key(lease.content_id, lease.token);
        let expiry_key = lease_expiry_key(lease.expires_at_ms, lease.token);
        if contents.get(content_key.as_slice())?.is_none()
            || expiries.get(expiry_key.as_slice())?.is_none()
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
    }
    if contents.len()? != indexed || expiries.len()? != indexed {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let pins = read.open_table(schema::CONTENT_PINS)?;
    let due = read.open_table(schema::CONTENT_PIN_DUE)?;
    let hashes = read.open_table(schema::CONTENT_PIN_HASHES)?;
    let (mut due_rows, mut hash_rows) = (0_u64, 0_u64);
    for row in pins.iter()? {
        let (key, value) = row?;
        let Some(record) = decode_content_key(key.value())
            .and_then(|content_id| decode_pin(content_id, value.value()))
            .ok()
        else {
            continue;
        };
        if let Some(due_ms) = refresh_due_ms(&record) {
            due_rows += 1;
            if due
                .get(pin_due_key(due_ms, record.content_id).as_slice())?
                .is_none()
            {
                return Err(ContentPinStoreError::InvalidRecord);
            }
        }
        hash_rows += 1;
        if hashes
            .get(pin_hash_key(record.hash, record.content_id).as_slice())?
            .is_none()
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
    }
    if due.len()? != due_rows || hashes.len()? != hash_rows {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    Ok(())
}

/// The bytes every pin row takes as stored, decodable or not.
fn stored_pin_bytes(
    pins: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<u64, redb::StorageError> {
    let mut total = 0_u64;
    for row in pins.iter()? {
        let (_, value) = row?;
        total = total.saturating_add(value.value().len() as u64);
    }
    Ok(total)
}

fn decodable_lease(key: &[u8], value: &[u8]) -> Option<ContentLease> {
    decode_lease_key(key)
        .and_then(|token| decode_lease(token, value))
        .ok()
}
