use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use super::*;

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
struct StoredClaim {
    version: u16,
    content_id: ContentId,
    token: ContentGcClaimToken,
    record_revision: u64,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    claimed_at_ms: u64,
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

pub(crate) fn encode_claim(claim: &ContentGcClaim) -> Result<Vec<u8>, ContentPinStoreError> {
    validate_claim(claim)?;
    encode_checked(
        &StoredClaim {
            version: CLAIM_VALUE_VERSION,
            content_id: claim.content_id,
            token: claim.token,
            record_revision: claim.record_revision,
            hash: claim.hash,
            ciphertext_bytes: claim.ciphertext_bytes,
            claimed_at_ms: claim.claimed_at_ms,
        },
        CLAIM_CHECKSUM_CONTEXT,
        MAX_CLAIM_RECORD_BYTES,
    )
}

pub(crate) fn decode_claim(
    key: ContentId,
    bytes: &[u8],
) -> Result<ContentGcClaim, ContentPinStoreError> {
    let stored: StoredClaim =
        decode_checked(bytes, CLAIM_CHECKSUM_CONTEXT, MAX_CLAIM_RECORD_BYTES)?;
    if stored.version != CLAIM_VALUE_VERSION || stored.content_id != key {
        return Err(ContentPinStoreError::InvalidRecord);
    }
    let claim = ContentGcClaim {
        content_id: stored.content_id,
        token: stored.token,
        record_revision: stored.record_revision,
        hash: stored.hash,
        ciphertext_bytes: stored.ciphertext_bytes,
        claimed_at_ms: stored.claimed_at_ms,
    };
    validate_claim(&claim)?;
    Ok(claim)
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

pub(crate) fn validate_claim(claim: &ContentGcClaim) -> Result<(), ContentPinStoreError> {
    validate_binding(claim.content_id, claim.hash, claim.ciphertext_bytes)?;
    if claim.token.as_bytes() == &[0; 16] || claim.record_revision == 0 {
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

pub(crate) fn write_pin(
    write: &redb::WriteTransaction,
    record: &ContentPinRecord,
) -> Result<(), ContentPinStoreError> {
    let value = encode_pin(record)?;
    let mut table = write.open_table(schema::CONTENT_PINS)?;
    let mut total = value.len();
    for row in table.iter()? {
        let (key, existing) = row?;
        if key.value() != record.content_id.as_bytes().as_slice() {
            total = total
                .checked_add(existing.value().len())
                .ok_or(ContentPinStoreError::MetadataQuota)?;
            if total > MAX_CONTENT_PIN_METADATA_BYTES_TOTAL {
                return Err(ContentPinStoreError::MetadataQuota);
            }
        }
    }
    table.insert(record.content_id.as_bytes().as_slice(), value.as_slice())?;
    Ok(())
}

pub(crate) fn remove_pin(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_PINS)?;
    table.remove(content_id.as_bytes().as_slice())?;
    drop(table);
    remove_quarantine_marker(write, content_id)?;
    Ok(())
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

pub(crate) fn write_lease(
    write: &redb::WriteTransaction,
    lease: &ContentLease,
) -> Result<(), ContentPinStoreError> {
    let value = encode_lease(lease)?;
    let mut table = write.open_table(schema::CONTENT_LEASES)?;
    table.insert(lease.token.as_bytes().as_slice(), value.as_slice())?;
    Ok(())
}

pub(crate) fn remove_lease(
    write: &redb::WriteTransaction,
    token: ContentLeaseToken,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_LEASES)?;
    table.remove(token.as_bytes().as_slice())?;
    Ok(())
}

pub(crate) fn active_leases_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<Vec<ContentLease>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_LEASES)?;
    let mut leases = Vec::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if lease.content_id == content_id && lease.expires_at_ms > now_ms {
            leases.push(lease);
        }
    }
    if leases.len() > MAX_CONTENT_LEASES_PER_CONTENT {
        return Err(ContentPinStoreError::LeaseQuota);
    }
    Ok(leases)
}

pub(crate) fn active_lease_count_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<usize, ContentPinStoreError> {
    Ok(active_leases_in_write(write, content_id, now_ms)?.len())
}

pub(crate) fn prune_expired_leases_in_write(
    write: &redb::WriteTransaction,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_LEASES)?;
    let mut expired = Vec::new();
    let mut affected = BTreeSet::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let token = decode_lease_key(key.value())?;
        let lease = decode_lease(token, value.value())?;
        if lease.expires_at_ms <= now_ms {
            expired.push(token);
            affected.insert(lease.content_id);
        }
    }
    drop(table);
    for token in expired {
        remove_lease(write, token)?;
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
        if Some(*content_id) == excluded || read_claim_in_write(write, *content_id)?.is_some() {
            continue;
        }
        let Some(mut record) = read_pin_in_write(write, *content_id)? else {
            return Err(ContentPinStoreError::InvalidRecord);
        };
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

pub(crate) fn recover_process_leases(
    database: &redb::Database,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    let write = database.begin_write()?;
    let table = write.open_table(schema::CONTENT_LEASES)?;
    let mut tokens = Vec::new();
    let mut affected = BTreeSet::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let token = decode_lease_key(key.value())?;
        let lease = decode_lease(token, value.value())?;
        tokens.push(token);
        affected.insert(lease.content_id);
    }
    drop(table);
    for token in tokens {
        remove_lease(&write, token)?;
    }
    rearm_pruned_content_in_write(&write, &affected, None, now_ms, 0)?;
    write.commit()?;
    Ok(())
}

pub(crate) fn read_claim_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<Option<ContentGcClaim>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_GC_CLAIMS)?;
    table
        .get(content_id.as_bytes().as_slice())?
        .map(|value| decode_claim(content_id, value.value()))
        .transpose()
}

pub(crate) fn write_claim(
    write: &redb::WriteTransaction,
    claim: &ContentGcClaim,
) -> Result<(), ContentPinStoreError> {
    let value = encode_claim(claim)?;
    let mut table = write.open_table(schema::CONTENT_GC_CLAIMS)?;
    table.insert(claim.content_id.as_bytes().as_slice(), value.as_slice())?;
    Ok(())
}

pub(crate) fn remove_claim(
    write: &redb::WriteTransaction,
    content_id: ContentId,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_GC_CLAIMS)?;
    table.remove(content_id.as_bytes().as_slice())?;
    Ok(())
}

pub(crate) fn enforce_new_content_quota(
    write: &redb::WriteTransaction,
    requested: u64,
) -> Result<(), ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    let quarantines = read_quarantines_in_write(write)?;
    let count = usize::try_from(table.len()?).map_err(|_| ContentPinStoreError::RecordQuota)?;
    if count.saturating_sub(quarantines.len()) >= MAX_CONTENT_PIN_RECORDS {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut total = requested;
    for row in table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        if quarantines.contains_key(&content_id) {
            continue;
        }
        let record = decode_pin(content_id, value.value())?;
        total = total
            .checked_add(record.ciphertext_bytes)
            .ok_or(ContentPinStoreError::ByteQuota)?;
        if total > MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL {
            return Err(ContentPinStoreError::ByteQuota);
        }
    }
    Ok(())
}

pub(crate) fn enforce_existing_content_quota(
    write: &redb::WriteTransaction,
    excluded_content_id: ContentId,
    requested: u64,
) -> Result<(), ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    let quarantines = read_quarantines_in_write(write)?;
    let count = usize::try_from(table.len()?).map_err(|_| ContentPinStoreError::RecordQuota)?;
    let normal_count = count.saturating_sub(quarantines.len());
    let projected_count = if quarantines.contains_key(&excluded_content_id) {
        normal_count
            .checked_add(1)
            .ok_or(ContentPinStoreError::RecordQuota)?
    } else {
        normal_count
    };
    if projected_count > MAX_CONTENT_PIN_RECORDS {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut total = requested;
    for row in table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        if content_id == excluded_content_id {
            continue;
        }
        if quarantines.contains_key(&content_id) {
            continue;
        }
        let record = decode_pin(content_id, value.value())?;
        total = total
            .checked_add(record.ciphertext_bytes)
            .ok_or(ContentPinStoreError::ByteQuota)?;
        if total > MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL {
            return Err(ContentPinStoreError::ByteQuota);
        }
    }
    Ok(())
}

pub(crate) fn enforce_orphan_quarantine_quota(
    write: &redb::WriteTransaction,
    requested: u64,
) -> Result<(), ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    let quarantines = read_quarantines_in_write(write)?;
    let count = usize::try_from(table.len()?).map_err(|_| ContentPinStoreError::RecordQuota)?;
    if count >= MAX_CONTENT_PIN_RECORDS_TOTAL {
        return Err(ContentPinStoreError::RecordQuota);
    }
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

pub(crate) fn audit(database: &redb::Database) -> Result<(), ContentPinStoreError> {
    let read = database.begin_read()?;
    let pins = read.open_table(schema::CONTENT_PINS)?;
    let count = usize::try_from(pins.len()?).map_err(|_| ContentPinStoreError::RecordQuota)?;
    if count > MAX_CONTENT_PIN_RECORDS_TOTAL {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut metadata_total = 0_usize;
    let mut records = BTreeMap::new();
    for row in pins.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        metadata_total = metadata_total
            .checked_add(value.value().len())
            .ok_or(ContentPinStoreError::MetadataQuota)?;
        if metadata_total > MAX_CONTENT_PIN_METADATA_BYTES_TOTAL {
            return Err(ContentPinStoreError::MetadataQuota);
        }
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
    if records.len().saturating_sub(quarantines.len()) > MAX_CONTENT_PIN_RECORDS {
        return Err(ContentPinStoreError::RecordQuota);
    }
    let mut physical_owners = BTreeMap::new();
    for (content_id, key, exact_bytes) in
        crate::physical_blobs::transaction::content_owner_bindings_in_read(
            &read,
            crate::MAX_PHYSICAL_BLOB_OWNERS,
        )?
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
    let mut normal_bytes = 0_u64;
    let mut quarantine_bytes = 0_u64;
    for record in records.values() {
        let total = if quarantines.contains(&record.content_id) {
            &mut quarantine_bytes
        } else {
            &mut normal_bytes
        };
        *total = total
            .checked_add(record.ciphertext_bytes)
            .ok_or(ContentPinStoreError::ByteQuota)?;
    }
    if normal_bytes > MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL
        || quarantine_bytes > MAX_CONTENT_QUARANTINE_CIPHERTEXT_BYTES_TOTAL
    {
        return Err(ContentPinStoreError::ByteQuota);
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

    let claims = read.open_table(schema::CONTENT_GC_CLAIMS)?;
    if claims.len()? > u64::try_from(MAX_CONTENT_PIN_RECORDS_TOTAL).unwrap_or(u64::MAX) {
        return Err(ContentPinStoreError::RecordQuota);
    }
    for row in claims.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        let claim = decode_claim(content_id, value.value())?;
        let record = records
            .get(&content_id)
            .ok_or(ContentPinStoreError::InvalidRecord)?;
        if claim.record_revision != record.revision
            || claim.hash != record.hash
            || claim.ciphertext_bytes != record.ciphertext_bytes
            || record.eligible_after_ms.is_none()
            || has_live_reference(record, claim.claimed_at_ms)
            || lease_counts.get(&content_id).copied().unwrap_or(0) != 0
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
    }
    Ok(())
}
