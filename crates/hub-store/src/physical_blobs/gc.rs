use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use super::{
    GC_CLAIMS, LEASES, OWNERS, RECORDS,
    codec::{
        claim_key, decode_claim, decode_lease, decode_lease_key, decode_owner, decode_owner_key,
        decode_record, decode_record_key, encode_claim, encode_record, lease_key, owner_key,
        record_key, validate_expected_tags,
    },
    model::{
        MAX_PHYSICAL_BLOB_BYTES_TOTAL, MAX_PHYSICAL_BLOB_GC_CANDIDATES, MAX_PHYSICAL_BLOB_LEASES,
        MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_OWNERS, MAX_PHYSICAL_BLOB_RECORDS,
        MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, MAX_PHYSICAL_BLOB_TAGS_TOTAL, PhysicalBlobApply,
        PhysicalBlobGcClaim, PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease,
        PhysicalBlobStoreError, PhysicalBlobTag,
    },
    transaction::{
        active_lease_count, all_lease_tokens, grace_after, next_revision, owner_count,
        owner_serve_class, physical_lease_set_is_compatible, read_record, validate_binding,
        validate_lease, validate_owner_binding, validate_record, validate_time,
    },
};
use crate::StoreError;

pub(crate) fn claims_in_read(
    read: &redb::ReadTransaction,
    limit: usize,
) -> Result<Vec<PhysicalBlobGcClaim>, PhysicalBlobStoreError> {
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_RECORDS {
        return Err(PhysicalBlobStoreError::InvalidLimit);
    };
    let table = read.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let mut rows = Vec::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        rows.push(decode_claim(decode_record_key(k.value())?, v.value())?);
        if rows.len() == limit {
            break;
        }
    }
    Ok(rows)
}

pub(crate) fn read_claim_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobGcClaim>, PhysicalBlobStoreError> {
    write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_claim(key, value.value()))
        .transpose()
}

pub(crate) fn claimed_keys_in_write(
    write: &redb::WriteTransaction,
) -> Result<BTreeSet<PhysicalBlobKey>, PhysicalBlobStoreError> {
    let table = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let mut keys = BTreeSet::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key = decode_record_key(key.value())?;
        decode_claim(key, value.value())?;
        keys.insert(key);
    }
    Ok(keys)
}
pub(crate) fn candidates_in_read(
    read: &redb::ReadTransaction,
    now: u64,
    lease_now: u64,
    limit: usize,
) -> Result<Vec<super::PhysicalBlobRecord>, PhysicalBlobStoreError> {
    validate_time(now)?;
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_GC_CANDIDATES {
        return Err(PhysicalBlobStoreError::InvalidLimit);
    };
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    let leases = read.open_table(LEASES).map_err(StoreError::from)?;
    let claims = read.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let mut owned = BTreeSet::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (blob, _) = decode_owner_key(key.value())?;
        decode_owner(blob, value.value())?;
        owned.insert(blob);
    }
    let mut active = BTreeSet::new();
    for row in leases.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if lease.expires_at_ms > lease_now {
            active.insert(lease.key);
        }
    }
    let mut claimed = BTreeSet::new();
    for row in claims.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let blob = decode_record_key(key.value())?;
        decode_claim(blob, value.value())?;
        claimed.insert(blob);
    }
    let mut out = Vec::new();
    for row in records.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let r = decode_record(decode_record_key(k.value())?, v.value())?;
        if r.eligible_after_ms.is_some_and(|at| at <= now)
            && !owned.contains(&r.key)
            && !active.contains(&r.key)
            && !claimed.contains(&r.key)
        {
            out.push(r)
        }
    }
    out.sort_by_key(|r| (r.last_used_at_ms, r.key));
    out.truncate(limit);
    Ok(out)
}
pub(crate) fn prune_expired_leases_in_write(
    write: &redb::WriteTransaction,
    now: u64,
    lease_now: u64,
) -> Result<(), PhysicalBlobStoreError> {
    let plan = plan_expired_leases_in_write(write, now, lease_now, None)?;
    apply_expired_lease_prune_in_write(write, plan)
}

pub(crate) struct ExpiredLeasePrunePlan {
    tokens: Vec<super::PhysicalBlobLeaseToken>,
    records: Vec<(PhysicalBlobKey, Vec<u8>)>,
}

impl ExpiredLeasePrunePlan {
    pub(crate) fn removed_count(&self) -> usize {
        self.tokens.len()
    }
}

pub(crate) fn plan_expired_leases_in_write(
    write: &redb::WriteTransaction,
    now: u64,
    lease_now: u64,
    skip_settle: Option<PhysicalBlobKey>,
) -> Result<ExpiredLeasePrunePlan, PhysicalBlobStoreError> {
    validate_time(now)?;
    let claims = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let mut claimed = BTreeSet::new();
    for row in claims.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let blob = decode_record_key(key.value())?;
        decode_claim(blob, value.value())?;
        claimed.insert(blob);
    }
    drop(claims);

    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    let mut expired_tokens = Vec::new();
    let mut expired_keys = BTreeSet::new();
    let mut active_keys = BTreeSet::new();
    for row in leases.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let token = decode_lease_key(key.value())?;
        let lease = decode_lease(token, value.value())?;
        if lease.expires_at_ms > lease_now {
            active_keys.insert(lease.key);
        } else if !claimed.contains(&lease.key) {
            expired_tokens.push(token);
            expired_keys.insert(lease.key);
        }
    }
    drop(leases);
    if expired_tokens.is_empty() {
        return Ok(ExpiredLeasePrunePlan {
            tokens: Vec::new(),
            records: Vec::new(),
        });
    }

    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let mut owned = BTreeSet::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (blob, _) = decode_owner_key(key.value())?;
        decode_owner(blob, value.value())?;
        owned.insert(blob);
    }
    drop(owners);

    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let mut updates = Vec::new();
    for key in expired_keys {
        if Some(key) == skip_settle || owned.contains(&key) || active_keys.contains(&key) {
            continue;
        }
        let mut record =
            read_record(&records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        if record.eligible_after_ms.is_some() {
            continue;
        }
        let effective_now = now.max(record.last_used_at_ms);
        record.revision = next_revision(record.revision)?;
        record.last_used_at_ms = effective_now;
        record.eligible_after_ms = Some(grace_after(effective_now)?.max(record.retain_until_ms));
        validate_record(&record)?;
        updates.push((record.key, encode_record(&record)?));
    }
    drop(records);
    Ok(ExpiredLeasePrunePlan {
        tokens: expired_tokens,
        records: updates,
    })
}

pub(crate) fn apply_expired_lease_prune_in_write(
    write: &redb::WriteTransaction,
    plan: ExpiredLeasePrunePlan,
) -> Result<(), PhysicalBlobStoreError> {
    let mut leases = write.open_table(LEASES).map_err(StoreError::from)?;
    for token in plan.tokens {
        leases
            .remove(lease_key(token).as_slice())
            .map_err(StoreError::from)?;
    }
    drop(leases);
    let mut records = write.open_table(RECORDS).map_err(StoreError::from)?;
    for (key, value) in plan.records {
        records
            .insert(record_key(key).as_slice(), value.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}
pub(crate) fn claim_in_write(
    write: &redb::WriteTransaction,
    input: super::PhysicalBlobClaimInput,
    lease_now: u64,
) -> Result<(PhysicalBlobGcClaim, PhysicalBlobApply), PhysicalBlobStoreError> {
    let super::PhysicalBlobClaimInput {
        key,
        exact_bytes: bytes,
        record_revision: revision,
        token,
        expected_tags,
        now_ms: now,
    } = input;
    validate_binding(key, bytes)?;
    validate_time(now)?;
    if token.as_bytes() == &[0; 16] {
        return Err(PhysicalBlobStoreError::InvalidToken);
    };
    let expected_tags = canonicalize_expected_tags(expected_tags)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let record = read_record(&records, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?;
    if record.exact_bytes != bytes
        || record.revision != revision
        || record.eligible_after_ms.is_none_or(|at| at > now)
    {
        return Err(PhysicalBlobStoreError::GcNotEligible);
    };
    let claims = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    if let Some(v) = claims
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
    {
        let old = decode_claim(key, v.value())?;
        if now < old.claimed_at_ms {
            return Err(PhysicalBlobStoreError::InvalidTime);
        };
        return if old.token == token
            && old.exact_bytes == bytes
            && old.record_revision == revision
            && old.expected_tags == expected_tags
        {
            Ok((old, PhysicalBlobApply::Duplicate))
        } else {
            Err(PhysicalBlobStoreError::ClaimConflict)
        };
    }
    let mut claimed_tags = BTreeSet::new();
    let mut total_tags = expected_tags.len();
    for row in claims.iter().map_err(StoreError::from)? {
        let (claim_key_bytes, claim_value) = row.map_err(StoreError::from)?;
        let claimed_key = decode_record_key(claim_key_bytes.value())?;
        let claim = decode_claim(claimed_key, claim_value.value())?;
        total_tags = total_tags
            .checked_add(claim.expected_tags.len())
            .ok_or(PhysicalBlobStoreError::TagQuota)?;
        for tag in claim.expected_tags {
            if !claimed_tags.insert(tag) {
                return Err(PhysicalBlobStoreError::InvalidRecord);
            }
        }
    }
    if total_tags > MAX_PHYSICAL_BLOB_TAGS_TOTAL {
        return Err(PhysicalBlobStoreError::TagQuota);
    }
    if expected_tags.iter().any(|tag| claimed_tags.contains(tag)) {
        return Err(PhysicalBlobStoreError::TagConflict);
    }
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    if owner_count(&owners, key)? != 0 || active_lease_count(&leases, key, lease_now)? != 0 {
        return Err(PhysicalBlobStoreError::GcNotEligible);
    };
    drop(leases);
    drop(owners);
    drop(claims);
    let claim = PhysicalBlobGcClaim {
        key,
        exact_bytes: bytes,
        token,
        record_revision: revision,
        claimed_at_ms: now,
        expected_tags,
    };
    let value = encode_claim(&claim)?;
    write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .insert(claim_key(key).as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok((claim, PhysicalBlobApply::Inserted))
}

fn canonicalize_expected_tags(
    mut tags: Vec<PhysicalBlobTag>,
) -> Result<Vec<PhysicalBlobTag>, PhysicalBlobStoreError> {
    if tags.len() > MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM {
        return Err(PhysicalBlobStoreError::TagQuota);
    }
    if tags.iter().any(|tag| match tag {
        PhysicalBlobTag::Content(content_id) => content_id.as_bytes() == &[0; 32],
        PhysicalBlobTag::Branding(branding_id) => branding_id.as_bytes() == &[0; 32],
        PhysicalBlobTag::SpaceAttachment(attachment_id) => attachment_id.as_bytes() == &[0; 32],
        PhysicalBlobTag::ScopedAttachment(content_id) => content_id.as_bytes() == &[0; 32],
    }) {
        return Err(PhysicalBlobStoreError::InvalidTag);
    }
    tags.sort_unstable();
    if tags.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(PhysicalBlobStoreError::InvalidTag);
    }
    validate_expected_tags(&tags)?;
    Ok(tags)
}
pub(crate) fn release_claim_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    token: PhysicalBlobGcClaimToken,
) -> Result<PhysicalBlobApply, PhysicalBlobStoreError> {
    let table = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let existing = table
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_claim(key, value.value()))
        .transpose()?;
    let Some(existing) = existing else {
        return Ok(PhysicalBlobApply::Duplicate);
    };
    if existing.token != token {
        return Err(PhysicalBlobStoreError::ClaimMismatch);
    };
    drop(table);
    write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .remove(claim_key(key).as_slice())
        .map_err(StoreError::from)?;
    Ok(PhysicalBlobApply::Deleted)
}
pub(crate) fn complete_claim_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    token: PhysicalBlobGcClaimToken,
    now: u64,
    lease_now: u64,
) -> Result<PhysicalBlobGcClaim, PhysicalBlobStoreError> {
    let claim = write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|v| decode_claim(key, v.value()))
        .transpose()?
        .ok_or(PhysicalBlobStoreError::ClaimMismatch)?;
    if claim.token != token {
        return Err(PhysicalBlobStoreError::ClaimMismatch);
    };
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let record = read_record(&records, key)?.ok_or(PhysicalBlobStoreError::ClaimMismatch)?;
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    if record.revision != claim.record_revision
        || record.exact_bytes != claim.exact_bytes
        || record.eligible_after_ms.is_none_or(|at| at > now)
        || owner_count(&owners, key)? != 0
        || active_lease_count(&leases, key, lease_now)? != 0
    {
        return Err(PhysicalBlobStoreError::ClaimMismatch);
    };
    let tokens = all_lease_tokens(&leases, key)?;
    drop(leases);
    drop(owners);
    drop(records);
    for token in tokens {
        write
            .open_table(LEASES)
            .map_err(StoreError::from)?
            .remove(lease_key(token).as_slice())
            .map_err(StoreError::from)?;
    }
    write
        .open_table(RECORDS)
        .map_err(StoreError::from)?
        .remove(record_key(key).as_slice())
        .map_err(StoreError::from)?;
    write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .remove(claim_key(key).as_slice())
        .map_err(StoreError::from)?;
    Ok(claim)
}
pub(crate) fn recover_process_leases_in_write(
    write: &redb::WriteTransaction,
    now: u64,
) -> Result<(), PhysicalBlobStoreError> {
    let table = write.open_table(LEASES).map_err(StoreError::from)?;
    let mut keys = BTreeSet::new();
    let mut tokens = Vec::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let token = decode_lease_key(k.value())?;
        let key = decode_lease(token, v.value())?.key;
        keys.insert(key);
        tokens.push((token, key))
    }
    drop(table);
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let mut owned = BTreeSet::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (blob, _) = decode_owner_key(key.value())?;
        decode_owner(blob, value.value())?;
        owned.insert(blob);
    }
    drop(owners);
    let claims = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    let mut claimed = BTreeSet::new();
    for row in claims.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let blob = decode_record_key(key.value())?;
        decode_claim(blob, value.value())?;
        claimed.insert(blob);
    }
    drop(claims);
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let mut updates = Vec::new();
    for key in keys {
        if owned.contains(&key) || claimed.contains(&key) {
            continue;
        }
        let mut record =
            read_record(&records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        if record.eligible_after_ms.is_some() {
            continue;
        }
        let effective_now = now.max(record.last_used_at_ms);
        record.revision = next_revision(record.revision)?;
        record.last_used_at_ms = effective_now;
        record.eligible_after_ms = Some(grace_after(effective_now)?.max(record.retain_until_ms));
        validate_record(&record)?;
        encode_record(&record)?;
        updates.push(record);
    }
    drop(records);
    for (token, _) in tokens {
        write
            .open_table(LEASES)
            .map_err(StoreError::from)?
            .remove(lease_key(token).as_slice())
            .map_err(StoreError::from)?;
    }
    for record in updates {
        let value = encode_record(&record)?;
        write
            .open_table(RECORDS)
            .map_err(StoreError::from)?
            .insert(record_key(record.key).as_slice(), value.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}

pub(crate) fn recover_process_leases(
    database: &redb::Database,
    now: u64,
) -> Result<(), PhysicalBlobStoreError> {
    let write = database.begin_write().map_err(StoreError::from)?;
    recover_process_leases_in_write(&write, now)?;
    write.commit().map_err(StoreError::from)?;
    Ok(())
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), PhysicalBlobStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    if records.len().map_err(StoreError::from)?
        > u64::try_from(MAX_PHYSICAL_BLOB_RECORDS).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::RecordQuota);
    };
    let mut known = BTreeMap::new();
    let mut bytes = 0_u64;
    for row in records.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let r = decode_record(decode_record_key(k.value())?, v.value())?;
        validate_record(&r)?;
        bytes = bytes
            .checked_add(r.exact_bytes)
            .ok_or(PhysicalBlobStoreError::ByteQuota)?;
        known.insert(r.key, r);
    }
    if bytes > MAX_PHYSICAL_BLOB_BYTES_TOTAL {
        return Err(PhysicalBlobStoreError::ByteQuota);
    };
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    if owners.len().map_err(StoreError::from)?
        > u64::try_from(MAX_PHYSICAL_BLOB_OWNERS).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::OwnerQuota);
    }
    let mut ids = BTreeSet::new();
    let mut owner_counts = BTreeMap::<PhysicalBlobKey, usize>::new();
    let mut serve_classes = BTreeMap::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let (blob, locator) = decode_owner_key(k.value())?;
        let owner = decode_owner(blob, v.value())?;
        let record = known
            .get(&blob)
            .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        validate_owner_binding(blob, record.exact_bytes, &owner)?;
        if owner_key(blob, &owner)? != k.value() || !ids.insert(locator) {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        let count = owner_counts.entry(blob).or_default();
        *count = count
            .checked_add(1)
            .ok_or(PhysicalBlobStoreError::OwnerQuota)?;
        if let Some(class) = owner_serve_class(&owner)
            && serve_classes
                .insert(blob, class)
                .is_some_and(|current| current != class)
        {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
    }
    if known
        .iter()
        .any(|(key, record)| record.serve_class != serve_classes.get(key).copied())
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let leases = read.open_table(LEASES).map_err(StoreError::from)?;
    if leases.len().map_err(StoreError::from)?
        > u64::try_from(MAX_PHYSICAL_BLOB_LEASES).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::LeaseQuota);
    }
    let mut lease_counts = BTreeMap::<PhysicalBlobKey, usize>::new();
    let mut lease_sets = BTreeMap::<PhysicalBlobKey, Vec<PhysicalBlobLease>>::new();
    for row in leases.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let lease = decode_lease(decode_lease_key(k.value())?, v.value())?;
        validate_lease(&lease)?;
        let record = known
            .get(&lease.key)
            .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        if lease.exact_bytes != record.exact_bytes {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        let count = lease_counts.entry(lease.key).or_default();
        *count = count
            .checked_add(1)
            .ok_or(PhysicalBlobStoreError::LeaseQuota)?;
        if *count > MAX_PHYSICAL_BLOB_LEASES_PER_BLOB {
            return Err(PhysicalBlobStoreError::LeaseQuota);
        }
        lease_sets.entry(lease.key).or_default().push(lease);
    }
    if lease_sets
        .values()
        .any(|leases| !physical_lease_set_is_compatible(leases))
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let claims = read.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    if claims.len().map_err(StoreError::from)?
        > u64::try_from(MAX_PHYSICAL_BLOB_RECORDS).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::RecordQuota);
    }
    let mut claimed = BTreeSet::new();
    let mut claimed_tags = BTreeSet::new();
    let mut total_tags = 0_usize;
    for row in claims.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let key = decode_record_key(k.value())?;
        let claim = decode_claim(key, v.value())?;
        total_tags = total_tags
            .checked_add(claim.expected_tags.len())
            .ok_or(PhysicalBlobStoreError::TagQuota)?;
        if total_tags > MAX_PHYSICAL_BLOB_TAGS_TOTAL
            || claim
                .expected_tags
                .iter()
                .any(|tag| !claimed_tags.insert(*tag))
        {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        let record = known
            .get(&key)
            .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        if claim.token.as_bytes() == &[0; 16]
            || claim.claimed_at_ms == 0
            || claim.exact_bytes != record.exact_bytes
            || claim.record_revision != record.revision
            || record.eligible_after_ms.is_none()
            || owner_counts.get(&key).copied().unwrap_or(0) != 0
            || !claimed.insert(key)
        {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
    }
    for (key, record) in &known {
        if (owner_counts.get(key).copied().unwrap_or(0) != 0
            || lease_counts.get(key).copied().unwrap_or(0) != 0)
            && record.eligible_after_ms.is_some()
            && !claimed.contains(key)
        {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
    }
    Ok(())
}
