use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use super::{
    ELIGIBLE, GC_CLAIMS, LEASES, OWNERS, RECORDS,
    codec::{
        claim_key, decode_claim, decode_lease, decode_lease_key, decode_owner, decode_owner_key,
        decode_record, decode_record_key, encode_claim, encode_record, lease_key, owner_key,
        validate_expected_tags,
    },
    model::{
        MAX_PHYSICAL_BLOB_CLAIMS_PAGE, MAX_PHYSICAL_BLOB_GC_CANDIDATES, MAX_PHYSICAL_BLOB_LEASES,
        MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM,
        MAX_PHYSICAL_BLOB_TAGS_TOTAL, PhysicalBlobApply, PhysicalBlobGcClaim,
        PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobStoreError,
        PhysicalBlobTag,
    },
    transaction::{
        active_lease_count, all_lease_tokens, decode_eligible_key, eligible_key, grace_after,
        next_revision, owner_count, owner_serve_class, physical_lease_set_is_compatible,
        put_record_row, read_record, remove_record_row, validate_binding, validate_lease,
        validate_owner, validate_record, validate_time,
    },
};
use crate::StoreError;

pub(crate) fn claims_in_read(
    read: &redb::ReadTransaction,
    limit: usize,
) -> Result<Vec<PhysicalBlobGcClaim>, PhysicalBlobStoreError> {
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_CLAIMS_PAGE {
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

/// The records collectable at `now`, at most `limit`, the earliest
/// collectable first (`(eligible after, blob)`), read through the eligibility
/// index (BE-02): one index row and one record per candidate, with a point read
/// of its claim and a prefix read of its owners, plus the rows of the blobs a
/// claim or a live lease holds -- never every record or owner. The lease rows
/// (bounded by [`super::MAX_PHYSICAL_BLOB_LEASES`]) are read once. An index row
/// its record disagrees with is skipped; the eligibility audit repairs it.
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
    let eligible = read.open_table(ELIGIBLE).map_err(StoreError::from)?;
    let mut active = BTreeSet::new();
    for row in leases.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if lease.expires_at_ms > lease_now {
            active.insert(lease.key);
        }
    }
    let end = eligible_key(now, PhysicalBlobKey::from_bytes([0xff; 32]));
    let mut out = Vec::new();
    for row in eligible
        .range::<&[u8]>(..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (index_key, _) = row.map_err(StoreError::from)?;
        let (eligible_after_ms, blob) = decode_eligible_key(index_key.value())?;
        if active.contains(&blob)
            || claims
                .get(claim_key(blob).as_slice())
                .map_err(StoreError::from)?
                .is_some()
            || owner_count(&owners, blob)? != 0
        {
            continue;
        }
        let Some(record) = read_record(&records, blob)? else {
            continue;
        };
        if record.eligible_after_ms != Some(eligible_after_ms) {
            continue;
        }
        out.push(record);
        if out.len() == limit {
            break;
        }
    }
    Ok(out)
}

/// Schema 124 and the eligibility repair (BE-02): the index row of every record
/// with a collection time. A record row that does not decode gets none; the
/// records' own audit reports it.
pub(crate) fn fill_eligible_rows(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let records = write.open_table(RECORDS)?;
    let mut eligible = write.open_table(ELIGIBLE)?;
    for row in records.iter()? {
        let (key, value) = row?;
        let Some(record) = decode_record_key(key.value())
            .and_then(|blob| decode_record(blob, value.value()))
            .ok()
        else {
            continue;
        };
        if let Some(at) = record.eligible_after_ms {
            eligible.insert(eligible_key(at, record.key).as_slice(), [].as_slice())?;
        }
    }
    Ok(())
}

/// Repair of the eligibility audit: drops the index and derives it again.
pub(crate) fn rebuild_eligible_rows(store: &crate::Store) -> Result<(), StoreError> {
    let write = store.database().begin_write()?;
    write.delete_table(ELIGIBLE)?;
    fill_eligible_rows(&write)?;
    write.commit()?;
    Ok(())
}

/// Checks that the eligibility index holds exactly the row of every record
/// with a collection time that decodes.
pub(crate) fn audit_eligible_rows(database: &redb::Database) -> Result<(), PhysicalBlobStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    let eligible = read.open_table(ELIGIBLE).map_err(StoreError::from)?;
    let mut indexed = 0_u64;
    for row in records.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let Some(record) = decode_record_key(key.value())
            .and_then(|blob| decode_record(blob, value.value()))
            .ok()
        else {
            continue;
        };
        if let Some(at) = record.eligible_after_ms {
            indexed += 1;
            if eligible
                .get(eligible_key(at, record.key).as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                return Err(PhysicalBlobStoreError::InvalidRecord);
            }
        }
    }
    if eligible.len().map_err(StoreError::from)? != indexed {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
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
    records: Vec<(PhysicalBlobKey, Option<u64>, Vec<u8>)>,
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
    // BE-02: a lease's claim and owners are read per blob, never every claim or owner row.
    let claims = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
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
        } else if claims
            .get(claim_key(lease.key).as_slice())
            .map_err(StoreError::from)?
            .map(|claim| decode_claim(lease.key, claim.value()))
            .transpose()?
            .is_none()
        {
            expired_tokens.push(token);
            expired_keys.insert(lease.key);
        }
    }
    drop(leases);
    drop(claims);
    if expired_tokens.is_empty() {
        return Ok(ExpiredLeasePrunePlan {
            tokens: Vec::new(),
            records: Vec::new(),
        });
    }

    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let mut updates = Vec::new();
    for key in expired_keys {
        if Some(key) == skip_settle || active_keys.contains(&key) || owner_count(&owners, key)? != 0
        {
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
        updates.push((
            record.key,
            record.eligible_after_ms,
            encode_record(&record)?,
        ));
    }
    drop(records);
    drop(owners);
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
    for (key, eligible_after_ms, value) in plan.records {
        put_record_row(write, key, eligible_after_ms, &value)?;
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
    remove_record_row(write, key)?;
    write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .remove(claim_key(key).as_slice())
        .map_err(StoreError::from)?;
    Ok(claim)
}
/// Drops every lease the previous process left and arms the records only
/// those leases held. A lease row that does not decode is dropped too, and
/// then every record nothing else holds is armed, since its blob is unknown.
/// Returns how many such rows were dropped.
pub(crate) fn recover_process_leases_in_write(
    write: &redb::WriteTransaction,
    now: u64,
) -> Result<usize, PhysicalBlobStoreError> {
    let table = write.open_table(LEASES).map_err(StoreError::from)?;
    let mut keys = BTreeSet::new();
    let mut rows = Vec::new();
    let mut undecodable = 0_usize;
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        match decode_lease_key(k.value()).and_then(|token| decode_lease(token, v.value())) {
            Ok(lease) => {
                keys.insert(lease.key);
            }
            Err(_) => undecodable += 1,
        }
        rows.push(k.value().to_vec());
    }
    drop(table);
    if undecodable != 0 {
        let records = write.open_table(RECORDS).map_err(StoreError::from)?;
        for row in records.iter().map_err(StoreError::from)? {
            let (k, v) = row.map_err(StoreError::from)?;
            let record = decode_record(decode_record_key(k.value())?, v.value())?;
            if record.eligible_after_ms.is_none() {
                keys.insert(record.key);
            }
        }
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
    let mut leases = write.open_table(LEASES).map_err(StoreError::from)?;
    for row in rows {
        leases.remove(row.as_slice()).map_err(StoreError::from)?;
    }
    drop(leases);
    for record in updates {
        let value = encode_record(&record)?;
        put_record_row(write, record.key, record.eligible_after_ms, &value)?;
    }
    Ok(undecodable)
}

pub(crate) fn recover_process_leases(
    database: &redb::Database,
    now: u64,
) -> Result<usize, PhysicalBlobStoreError> {
    let write = database.begin_write().map_err(StoreError::from)?;
    let undecodable = recover_process_leases_in_write(&write, now)?;
    write.commit().map_err(StoreError::from)?;
    Ok(undecodable)
}

/// Checks that the rows agree with each other. Neither the record count nor
/// the bytes they hold are capped: the content storage budget bounds them
/// without failing a check (R-STORE-2).
pub(crate) fn audit(database: &redb::Database) -> Result<(), PhysicalBlobStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    let mut known = BTreeMap::new();
    for row in records.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let r = decode_record(decode_record_key(k.value())?, v.value())?;
        validate_record(&r)?;
        known.insert(r.key, r);
    }
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    let mut ids = BTreeSet::new();
    let mut owner_counts = BTreeMap::<PhysicalBlobKey, usize>::new();
    let mut serve_classes = BTreeMap::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let (blob, locator) = decode_owner_key(k.value())?;
        let owner = decode_owner(blob, v.value())?;
        validate_owner(&owner)?;
        if !known.contains_key(&blob)
            || owner_key(blob, &owner)? != k.value()
            || !ids.insert(locator)
        {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        *owner_counts.entry(blob).or_default() += 1;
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
