use std::collections::BTreeMap;

use redb::{ReadableTable, ReadableTableMetadata};

use super::{
    ELIGIBLE, GC_CLAIMS, LEASE_BLOBS, LEASE_EXPIRIES, LEASES, OWNERS, RECORDS,
    codec::{
        claim_key, decode_lease, decode_lease_key, decode_owner, decode_owner_key, decode_record,
        encode_lease, encode_owner, encode_record, lease_key, owner_key, record_key,
    },
    model::{
        MAX_PHYSICAL_BLOB_CUSTODY_PAGE, MAX_PHYSICAL_BLOB_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_LEASES,
        MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_OWNERS, PHYSICAL_BLOB_GC_GRACE_MS,
        PhysicalBlobApply, PhysicalBlobCustody, PhysicalBlobKey, PhysicalBlobLease,
        PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner,
        PhysicalBlobOwnerKind, PhysicalBlobRecord, PhysicalBlobServeClass, PhysicalBlobStoreError,
    },
};

pub(crate) use super::gc::{
    candidates_in_read, claim_in_write, claims_in_read, complete_claim_in_write,
    read_claim_in_write, release_claim_in_write,
};

pub(crate) fn get_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
    let table = read.open_table(RECORDS)?;
    table
        .get(record_key(key).as_slice())?
        .map(|value| decode_record(key, value.value()))
        .transpose()
}

pub(crate) fn require_exact_record_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
    let table = write.open_table(RECORDS)?;
    let record = read_record(&table, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?;
    require_record_binding(&record, exact_bytes)?;
    Ok(record)
}

#[cfg(test)]
pub(crate) fn replace_record_for_test(
    write: &redb::WriteTransaction,
    record: &PhysicalBlobRecord,
) -> Result<(), PhysicalBlobStoreError> {
    write_record(write, record)
}

pub(crate) fn owners_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
    limit: usize,
) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let table = read.open_table(OWNERS)?;
    list_owners(&table, key, limit)
}

/// Every record at least one owner holds, with its owners' kinds, in key
/// order (test round 1, T38). One pass over the owner table.
pub(crate) fn custody_in_read(
    read: &redb::ReadTransaction,
) -> Result<Vec<PhysicalBlobCustody>, PhysicalBlobStoreError> {
    let owners = read.open_table(OWNERS)?;
    let records = read.open_table(RECORDS)?;
    let mut held = BTreeMap::<PhysicalBlobKey, Vec<PhysicalBlobOwnerKind>>::new();
    for row in owners.iter()? {
        let (stored_key, value) = row?;
        let (key, _) = decode_owner_key(stored_key.value())?;
        let owner = decode_owner(key, value.value())?;
        if owner_key(key, &owner)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        held.entry(key).or_default().push(owner.kind);
    }
    held.into_iter()
        .map(|(key, owners)| {
            let record =
                read_record(&records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
            Ok(PhysicalBlobCustody { record, owners })
        })
        .collect()
}

/// One page of [`custody_in_read`]: at most `limit` held records after
/// `after`, in key order. Reads the owner rows of the page alone, plus the one
/// row that ends it.
pub(crate) fn custody_page_in_read(
    read: &redb::ReadTransaction,
    after: Option<PhysicalBlobKey>,
    limit: usize,
) -> Result<Vec<PhysicalBlobCustody>, PhysicalBlobStoreError> {
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_CUSTODY_PAGE {
        return Err(PhysicalBlobStoreError::InvalidLimit);
    }
    let start = after.map(owner_prefix_end);
    let lower = match &start {
        None => std::ops::Bound::Unbounded,
        // `after` was the last possible key: nothing follows it.
        Some(None) => return Ok(Vec::new()),
        Some(Some(start)) => std::ops::Bound::Included(start.as_slice()),
    };
    let owners = read.open_table(OWNERS)?;
    let records = read.open_table(RECORDS)?;
    let mut page: Vec<PhysicalBlobCustody> = Vec::new();
    for row in owners.range::<&[u8]>((lower, std::ops::Bound::Unbounded))? {
        let (stored_key, value) = row?;
        let (key, _) = decode_owner_key(stored_key.value())?;
        let owner = decode_owner(key, value.value())?;
        if owner_key(key, &owner)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if let Some(last) = page.last_mut().filter(|last| last.record.key == key) {
            last.owners.push(owner.kind);
            continue;
        }
        if page.len() == limit {
            break;
        }
        let record = read_record(&records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
        page.push(PhysicalBlobCustody {
            record,
            owners: vec![owner.kind],
        });
    }
    Ok(page)
}

/// Marks a held record used at `now_ms` (test round 1, T38): the recency its
/// eviction orders by. A record no owner or lease holds any more, one under a
/// collection claim, and a `now_ms` not past the last use are left as they
/// are.
pub(crate) fn touch_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    now_ms: u64,
) -> Result<bool, PhysicalBlobStoreError> {
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS)?;
    let Some(mut record) = read_record(&records, key)? else {
        return Ok(false);
    };
    drop(records);
    if record.eligible_after_ms.is_some() || now_ms <= record.last_used_at_ms {
        return Ok(false);
    }
    if write
        .open_table(GC_CLAIMS)?
        .get(claim_key(key).as_slice())?
        .is_some()
    {
        return Ok(false);
    }
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    write_record(write, &record)?;
    Ok(true)
}

pub(crate) fn effective_now_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    requested_now_ms: u64,
) -> Result<u64, PhysicalBlobStoreError> {
    validate_time(requested_now_ms)?;
    let records = write.open_table(RECORDS)?;
    Ok(read_record(&records, key)?
        .map(|record| record.last_used_at_ms.max(requested_now_ms))
        .unwrap_or(requested_now_ms))
}
pub(crate) fn has_exact_owner_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<bool, PhysicalBlobStoreError> {
    validate_owner(owner)?;
    let exact_owner_key = owner_key(key, owner)?;
    let owners = write.open_table(OWNERS)?;
    let Some(value) = owners.get(exact_owner_key.as_slice())? else {
        return Ok(false);
    };
    Ok(decode_owner(key, value.value())? == *owner)
}

pub(crate) fn add_owner_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: PhysicalBlobOwner,
    now_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_owner(&owner)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS)?;
    let current = read_record(&records, key)?;
    if let Some(record) = &current {
        require_record_binding(record, exact_bytes)?;
    }
    let now_ms = current
        .as_ref()
        .map_or(now_ms, |record| use_time(record, now_ms));
    let claims = write.open_table(GC_CLAIMS)?;
    if claims.get(claim_key(key).as_slice())?.is_some() {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let owners = write.open_table(OWNERS)?;
    let (_, stored_serve_class) = validate_owner_state(&owners, key, current.as_ref())?;
    validate_lease_rows(&blob_leases_in_write(write, key)?, current.is_some())?;
    let candidate_serve_class = owner_serve_class(&owner);
    if stored_serve_class.is_some()
        && candidate_serve_class.is_some()
        && stored_serve_class != candidate_serve_class
    {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    let exact_owner_key = owner_key(key, &owner)?;
    if let Some(value) = owners.get(exact_owner_key.as_slice())? {
        let existing = decode_owner(key, value.value())?;
        return if existing == owner {
            Ok((
                current.ok_or(PhysicalBlobStoreError::InvalidRecord)?,
                PhysicalBlobApply::Duplicate,
            ))
        } else {
            Err(PhysicalBlobStoreError::OwnerConflict)
        };
    }
    super::owner_locator_index::require_unique_in_write(write, &owners, &owner)?;
    let existed = current.is_some();
    drop(owners);
    drop(claims);
    drop(records);
    let mut record = current.unwrap_or(PhysicalBlobRecord {
        key,
        exact_bytes,
        serve_class: None,
        revision: 0,
        retain_until_ms: 0,
        eligible_after_ms: None,
        last_used_at_ms: now_ms,
    });
    record.serve_class = stored_serve_class.or(candidate_serve_class);
    record.revision = next_revision(record.revision)?;
    record.eligible_after_ms = None;
    record.last_used_at_ms = now_ms;
    write_record(write, &record)?;
    let value = encode_owner(key, &owner)?;
    write
        .open_table(OWNERS)?
        .insert(exact_owner_key.as_slice(), value.as_slice())?;
    super::owner_locator_index::inserted_in_write(write, key, &owner)?;
    Ok((
        record,
        if existed {
            PhysicalBlobApply::Updated
        } else {
            PhysicalBlobApply::Inserted
        },
    ))
}

/// Transfer one exact logical copy owner without an ownerless/GC interval.
/// The caller must serialize the mirror-set generation and recheck the last
/// mirrored-room interest in `content_id` before a downgrade. ContentId is
/// shared custody, not a per-room reference count; this ledger cannot infer
/// that roomA was the final interested room. Other owners/leases are unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn swap_scoped_attachment_mirror_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    content_id: hub_core::ids::ContentId,
    expected_revision: u64,
    mirror: bool,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_time(now_ms)?;
    let current = {
        let table = write.open_table(RECORDS)?;
        read_record(&table, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?
    };
    require_record_binding(&current, exact_bytes)?;
    let now_ms = use_time(&current, now_ms);
    if current.revision != expected_revision {
        return Err(PhysicalBlobStoreError::RevisionConflict {
            expected: expected_revision,
            actual: current.revision,
        });
    }
    let old = PhysicalBlobOwner {
        kind: if mirror {
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
        } else {
            PhysicalBlobOwnerKind::ScopedAttachmentMirror(content_id)
        },
    };
    let new = PhysicalBlobOwner {
        kind: if mirror {
            PhysicalBlobOwnerKind::ScopedAttachmentMirror(content_id)
        } else {
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
        },
    };
    if !has_exact_owner_in_write(write, key, &old)? {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    add_owner_in_write(write, key, exact_bytes, new, now_ms)?;
    let (record, change) =
        remove_owner_in_write(write, key, exact_bytes, &old, now_ms, lease_now_ms)?;
    if change == PhysicalBlobApply::Duplicate {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    Ok(record)
}

/// Removes one exact mirror owner instead of handing it to a copy (the user freeing what a
/// mirror kept). Every other owner stays; a blob left with none is due for the ordinary
/// collection after its grace, like any other release.
pub(crate) fn release_scoped_attachment_mirror_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    content_id: hub_core::ids::ContentId,
    expected_revision: u64,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_time(now_ms)?;
    let current = {
        let table = write.open_table(RECORDS)?;
        read_record(&table, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?
    };
    require_record_binding(&current, exact_bytes)?;
    let now_ms = use_time(&current, now_ms);
    if current.revision != expected_revision {
        return Err(PhysicalBlobStoreError::RevisionConflict {
            expected: expected_revision,
            actual: current.revision,
        });
    }
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(content_id),
    };
    if !has_exact_owner_in_write(write, key, &mirror)? {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    let (record, change) =
        remove_owner_in_write(write, key, exact_bytes, &mirror, now_ms, lease_now_ms)?;
    if change == PhysicalBlobApply::Duplicate {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    Ok(record)
}

#[cfg(test)]
thread_local! {
    static OWNER_STATE_VISITED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
pub(super) fn reset_owner_state_visited_rows() {
    OWNER_STATE_VISITED_ROWS.with(|rows| rows.set(0));
}
#[cfg(test)]
pub(super) fn owner_state_visited_rows() -> usize {
    OWNER_STATE_VISITED_ROWS.with(std::cell::Cell::get)
}

/// Exclusive successor of the complete blob prefix, independent of owner-key
/// shape. Using a fixed65-byte upper bound would hide malformed longer keys.
fn owner_prefix_end(key: PhysicalBlobKey) -> Option<[u8; 32]> {
    let mut end = *key.as_bytes();
    for byte in end.iter_mut().rev() {
        if *byte != u8::MAX {
            *byte += 1;
            return Some(end);
        }
        *byte = 0;
    }
    None
}

fn owner_state(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    excluding: Option<&[u8]>,
) -> Result<(usize, Option<PhysicalBlobServeClass>), PhysicalBlobStoreError> {
    let mut count = 0_usize;
    let mut class = None;
    let end = owner_prefix_end(key);
    let upper = end.as_ref().map_or(std::ops::Bound::Unbounded, |end| {
        std::ops::Bound::Excluded(end.as_slice())
    });
    for row in
        owners.range::<&[u8]>((std::ops::Bound::Included(key.as_bytes().as_slice()), upper))?
    {
        #[cfg(test)]
        OWNER_STATE_VISITED_ROWS.with(|rows| rows.set(rows.get().saturating_add(1)));
        let (stored_key, value) = row?;
        let (existing_key, _) = decode_owner_key(stored_key.value())?;
        if existing_key != key {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        let existing = decode_owner(existing_key, value.value())?;
        if owner_key(existing_key, &existing)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        // Validate even an excluded row before removing its contribution.
        if excluding != Some(stored_key.value()) {
            count += 1;
            let existing_class = owner_serve_class(&existing);
            if class.is_some() && existing_class.is_some() && class != existing_class {
                return Err(PhysicalBlobStoreError::InvalidRecord);
            }
            class = class.or(existing_class);
        }
    }
    Ok((count, class))
}

fn validate_owner_state(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    current: Option<&PhysicalBlobRecord>,
) -> Result<(usize, Option<PhysicalBlobServeClass>), PhysicalBlobStoreError> {
    let state = owner_state(owners, key, None)?;
    match current {
        Some(record) if record.serve_class != state.1 => Err(PhysicalBlobStoreError::InvalidRecord),
        None if state.0 != 0 => Err(PhysicalBlobStoreError::InvalidRecord),
        _ => Ok(state),
    }
}

/// A blob with no record has no lease row, expired ones included.
fn validate_lease_rows(
    leases: &[PhysicalBlobLease],
    record_exists: bool,
) -> Result<(), PhysicalBlobStoreError> {
    if !record_exists && !leases.is_empty() {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
}

pub(super) fn owner_serve_class(owner: &PhysicalBlobOwner) -> Option<PhysicalBlobServeClass> {
    match &owner.kind {
        PhysicalBlobOwnerKind::Content(_) => Some(PhysicalBlobServeClass::Generic),
        // ADR 0055 plan slice S23b2: a scoped attachment is a multi-recipient,
        // room-scoped blob retained on behalf of a channel rather than a
        // single content-DM recipient, served to the other channel members
        // (decision 21, slice S23c).
        PhysicalBlobOwnerKind::ScopedAttachment(_)
        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(_)
        | PhysicalBlobOwnerKind::ScopedAttachmentMirror(_) => Some(PhysicalBlobServeClass::Space),
    }
}

pub(crate) fn remove_owner_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: &PhysicalBlobOwner,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    remove_owner_with_floor_in_write(write, key, exact_bytes, owner, now_ms, lease_now_ms, now_ms)
}

pub(crate) fn admit_unowned_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    now_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS)?;
    let current = read_record(&records, key)?;
    if let Some(record) = current.as_ref() {
        require_record_binding(record, exact_bytes)?;
    }
    let now_ms = current
        .as_ref()
        .map_or(now_ms, |record| use_time(record, now_ms));
    if write
        .open_table(GC_CLAIMS)?
        .get(claim_key(key).as_slice())?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let owners = write.open_table(OWNERS)?;
    let (owner_count, _) = validate_owner_state(&owners, key, current.as_ref())?;
    let leases = blob_leases_in_write(write, key)?;
    validate_lease_rows(&leases, current.is_some())?;
    let has_lease_rows = !leases.is_empty();
    drop(owners);
    drop(records);

    if let Some(record) = current.as_ref()
        && (owner_count != 0 || has_lease_rows || record.eligible_after_ms.is_some())
    {
        return Ok((record.clone(), PhysicalBlobApply::Duplicate));
    }
    let existed = current.is_some();
    let mut record = current.unwrap_or(PhysicalBlobRecord {
        key,
        exact_bytes,
        serve_class: None,
        revision: 0,
        retain_until_ms: now_ms,
        eligible_after_ms: None,
        last_used_at_ms: now_ms,
    });
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    record.retain_until_ms = record.retain_until_ms.max(now_ms);
    record.eligible_after_ms = Some(grace_after(now_ms)?.max(record.retain_until_ms));
    write_record(write, &record)?;
    Ok((
        record,
        if existed {
            PhysicalBlobApply::Updated
        } else {
            PhysicalBlobApply::Inserted
        },
    ))
}

pub(crate) fn remove_owner_with_floor_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: &PhysicalBlobOwner,
    now_ms: u64,
    lease_now_ms: u64,
    eligible_not_before_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_owner(owner)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS)?;
    let current = read_record(&records, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?;
    require_record_binding(&current, exact_bytes)?;
    let now_ms = use_time(&current, now_ms);
    let owner_key = owner_key(key, owner)?;
    let owners = write.open_table(OWNERS)?;
    validate_owner_state(&owners, key, Some(&current))?;
    let existing = owners
        .get(owner_key.as_slice())?
        .map(|value| decode_owner(key, value.value()))
        .transpose()?;
    let Some(existing) = existing else {
        return Ok((current, PhysicalBlobApply::Duplicate));
    };
    if existing != *owner {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    let (remaining, remaining_serve_class) = owner_state(&owners, key, Some(owner_key.as_slice()))?;
    let active_leases = active_lease_count_in_write(write, key, lease_now_ms)?;
    drop(owners);
    drop(records);
    let mut record = current;
    record.serve_class = remaining_serve_class;
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    record.retain_until_ms = record.retain_until_ms.max(eligible_not_before_ms);
    if remaining == 0 && active_leases == 0 {
        record.eligible_after_ms = Some(grace_after(now_ms)?.max(record.retain_until_ms));
    }
    write_record(write, &record)?;
    write.open_table(OWNERS)?.remove(owner_key.as_slice())?;
    super::owner_locator_index::removed_in_write(write, key, owner)?;
    Ok((record, PhysicalBlobApply::Updated))
}

pub(crate) fn acquire_lease_in_write(
    write: &redb::WriteTransaction,
    input: super::PhysicalBlobLeaseInput,
    lease_now_ms: u64,
) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
    let super::PhysicalBlobLeaseInput {
        key,
        exact_bytes,
        token,
        scope,
        kind,
        now_ms,
        ttl_ms,
    } = input;
    validate_binding(key, exact_bytes)?;
    validate_token(token.as_bytes())?;
    validate_time(now_ms)?;
    if ttl_ms == 0 || ttl_ms > MAX_PHYSICAL_BLOB_LEASE_TTL_MS {
        return Err(PhysicalBlobStoreError::LeaseTtl);
    }
    let expires_at_ms = lease_now_ms
        .checked_add(ttl_ms)
        .ok_or(PhysicalBlobStoreError::InvalidTime)?;
    let records = write.open_table(RECORDS)?;
    let current = read_record(&records, key)?;
    if let Some(record) = current.as_ref() {
        require_record_binding(record, exact_bytes)?;
    }
    let now_ms = current
        .as_ref()
        .map_or(now_ms, |record| use_time(record, now_ms));
    let owners = write.open_table(OWNERS)?;
    validate_owner_state(&owners, key, current.as_ref())?;
    drop(owners);
    if write
        .open_table(GC_CLAIMS)?
        .get(claim_key(key).as_slice())?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let lease = PhysicalBlobLease {
        token,
        key,
        exact_bytes,
        scope,
        kind,
        acquired_at_ms: lease_now_ms,
        expires_at_ms,
    };
    validate_lease(&lease)?;
    let mut active = blob_leases_in_write(write, key)?;
    validate_lease_rows(&active, current.is_some())?;
    active.retain(|lease| lease.expires_at_ms > lease_now_ms);
    let leases = write.open_table(LEASES)?;
    let existing = leases
        .get(lease_key(token).as_slice())?
        .map(|value| decode_lease(token, value.value()))
        .transpose()?;
    if let Some(existing) = existing.as_ref() {
        if lease_now_ms < existing.acquired_at_ms {
            return Err(PhysicalBlobStoreError::InvalidTime);
        }
        if existing.key != key
            || existing.exact_bytes != exact_bytes
            || existing.scope != scope
            || existing.kind != kind
        {
            return Err(PhysicalBlobStoreError::LeaseConflict);
        }
    }
    let stored_lease_count = leases.len()?;
    if let Some(existing) = existing.filter(|lease| lease.expires_at_ms > lease_now_ms) {
        if !physical_lease_set_is_compatible(&active) {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        return Ok((existing, PhysicalBlobApply::Duplicate));
    }
    let active_for_scope = active
        .iter()
        .filter(|lease| lease.scope == scope)
        .collect::<Vec<_>>();
    if match kind {
        PhysicalBlobLeaseKind::Import | PhysicalBlobLeaseKind::Download => {
            !active_for_scope.is_empty()
        }
        PhysicalBlobLeaseKind::Serve => active_for_scope
            .iter()
            .any(|lease| lease.kind != PhysicalBlobLeaseKind::Serve),
    } {
        return Err(PhysicalBlobStoreError::LeaseConflict);
    }
    let active_for_blob = active.len();
    drop(leases);
    drop(records);
    let prune = super::gc::plan_expired_leases_in_write(write, now_ms, lease_now_ms, Some(key))?;
    let retained_lease_count = stored_lease_count
        .checked_sub(u64::try_from(prune.removed_count()).unwrap_or(u64::MAX))
        .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    if retained_lease_count >= u64::try_from(MAX_PHYSICAL_BLOB_LEASES).unwrap_or(u64::MAX)
        || active_for_blob >= MAX_PHYSICAL_BLOB_LEASES_PER_BLOB
    {
        return Err(PhysicalBlobStoreError::LeaseQuota);
    }
    let mut record = current.unwrap_or(PhysicalBlobRecord {
        key,
        exact_bytes,
        serve_class: None,
        revision: 0,
        retain_until_ms: 0,
        eligible_after_ms: None,
        last_used_at_ms: now_ms,
    });
    record.revision = next_revision(record.revision)?;
    record.eligible_after_ms = None;
    record.last_used_at_ms = now_ms;
    validate_record(&record)?;
    let record_value = encode_record(&record)?;
    super::gc::apply_expired_lease_prune_in_write(write, prune)?;
    put_record_row(write, key, record.eligible_after_ms, &record_value)?;
    put_lease_row(write, &lease)?;
    Ok((lease, PhysicalBlobApply::Inserted))
}

pub(crate) fn release_lease_in_write(
    write: &redb::WriteTransaction,
    token: PhysicalBlobLeaseToken,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_token(token.as_bytes())?;
    validate_time(now_ms)?;
    let leases = write.open_table(LEASES)?;
    let existing = leases
        .get(lease_key(token).as_slice())?
        .map(|value| decode_lease(token, value.value()))
        .transpose()?;
    drop(leases);
    let Some(lease) = existing else {
        return Err(PhysicalBlobStoreError::RecordMissing);
    };
    if write
        .open_table(GC_CLAIMS)?
        .get(claim_key(lease.key).as_slice())?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let records = write.open_table(RECORDS)?;
    let current = read_record(&records, lease.key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    require_record_binding(&current, lease.exact_bytes)?;
    let now_ms = use_time(&current, now_ms);
    let active_after = active_lease_count_in_write(write, lease.key, lease_now_ms)?
        .checked_sub((lease.expires_at_ms > lease_now_ms) as usize)
        .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    let owners = write.open_table(OWNERS)?;
    let owner_count = owner_count(&owners, lease.key)?;
    drop(owners);
    drop(records);
    let mut record = current;
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    if owner_count == 0 && active_after == 0 {
        record.eligible_after_ms = Some(grace_after(now_ms)?.max(record.retain_until_ms));
    }
    write_record(write, &record)?;
    remove_lease_row(write, token)?;
    Ok((lease, PhysicalBlobApply::Deleted))
}

pub(crate) fn renew_lease_in_write(
    write: &redb::WriteTransaction,
    token: PhysicalBlobLeaseToken,
    now_ms: u64,
    lease_now_ms: u64,
    ttl_ms: u64,
) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_token(token.as_bytes())?;
    validate_time(now_ms)?;
    if ttl_ms == 0 || ttl_ms > MAX_PHYSICAL_BLOB_LEASE_TTL_MS {
        return Err(PhysicalBlobStoreError::LeaseTtl);
    }
    let expires_at_ms = lease_now_ms
        .checked_add(ttl_ms)
        .ok_or(PhysicalBlobStoreError::InvalidTime)?;
    let leases = write.open_table(LEASES)?;
    let mut lease = leases
        .get(lease_key(token).as_slice())?
        .map(|value| decode_lease(token, value.value()))
        .transpose()?
        .ok_or(PhysicalBlobStoreError::RecordMissing)?;
    if lease.expires_at_ms <= lease_now_ms {
        return Err(PhysicalBlobStoreError::LeaseConflict);
    }
    if lease_now_ms < lease.acquired_at_ms {
        return Err(PhysicalBlobStoreError::InvalidTime);
    }
    if write
        .open_table(GC_CLAIMS)?
        .get(claim_key(lease.key).as_slice())?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    if expires_at_ms <= lease.expires_at_ms {
        return Ok((lease, PhysicalBlobApply::Duplicate));
    }
    let records = write.open_table(RECORDS)?;
    let mut record =
        read_record(&records, lease.key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    require_record_binding(&record, lease.exact_bytes)?;
    let now_ms = use_time(&record, now_ms);
    lease.acquired_at_ms = lease_now_ms;
    lease.expires_at_ms = expires_at_ms;
    record.revision = next_revision(record.revision)?;
    record.eligible_after_ms = None;
    record.last_used_at_ms = now_ms;
    validate_record(&record)?;
    validate_lease(&lease)?;
    let record_value = encode_record(&record)?;
    drop(records);
    drop(leases);
    put_record_row(write, record.key, record.eligible_after_ms, &record_value)?;
    put_lease_row(write, &lease)?;
    Ok((lease, PhysicalBlobApply::Updated))
}

pub(crate) fn read_record(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
    table
        .get(record_key(key).as_slice())?
        .map(|value| decode_record(key, value.value()))
        .transpose()
}

fn write_record(
    write: &redb::WriteTransaction,
    record: &PhysicalBlobRecord,
) -> Result<(), PhysicalBlobStoreError> {
    validate_record(record)?;
    let value = encode_record(record)?;
    put_record_row(write, record.key, record.eligible_after_ms, &value)
}

/// The eligibility index key of a record collectable from `eligible_after_ms` (BE-02).
pub(super) fn eligible_key(eligible_after_ms: u64, key: PhysicalBlobKey) -> [u8; 40] {
    let mut out = [0_u8; 40];
    out[..8].copy_from_slice(&eligible_after_ms.to_be_bytes());
    out[8..].copy_from_slice(key.as_bytes());
    out
}

/// The collection time and blob of an eligibility index key.
pub(super) fn decode_eligible_key(
    bytes: &[u8],
) -> Result<(u64, PhysicalBlobKey), PhysicalBlobStoreError> {
    if bytes.len() != 40 {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let eligible_after_ms = u64::from_be_bytes(
        bytes[..8]
            .try_into()
            .map_err(|_| PhysicalBlobStoreError::InvalidRecord)?,
    );
    Ok((
        eligible_after_ms,
        super::codec::decode_record_key(&bytes[8..])?,
    ))
}

/// Writes one encoded record row, collectable from `eligible_after_ms`, and
/// moves its eligibility index row with it (BE-02). Every record write goes
/// through here or [`remove_record_row`]. A replaced row that does not decode
/// leaves its index row to the eligibility audit.
pub(super) fn put_record_row(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    eligible_after_ms: Option<u64>,
    value: &[u8],
) -> Result<(), PhysicalBlobStoreError> {
    let mut records = write.open_table(RECORDS)?;
    let old = records
        .insert(record_key(key).as_slice(), value)?
        .and_then(|old| decode_record(key, old.value()).ok())
        .and_then(|old| old.eligible_after_ms);
    drop(records);
    reindex_eligible(write, key, old, eligible_after_ms)
}

/// Removes one record row and its eligibility index row (BE-02).
pub(super) fn remove_record_row(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
) -> Result<(), PhysicalBlobStoreError> {
    let mut records = write.open_table(RECORDS)?;
    let old = records
        .remove(record_key(key).as_slice())?
        .and_then(|old| decode_record(key, old.value()).ok())
        .and_then(|old| old.eligible_after_ms);
    drop(records);
    reindex_eligible(write, key, old, None)
}

fn reindex_eligible(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    old: Option<u64>,
    new: Option<u64>,
) -> Result<(), PhysicalBlobStoreError> {
    if old == new {
        return Ok(());
    }
    let mut eligible = write.open_table(ELIGIBLE)?;
    if let Some(at) = old {
        eligible.remove(eligible_key(at, key).as_slice())?;
    }
    if let Some(at) = new {
        eligible.insert(eligible_key(at, key).as_slice(), [].as_slice())?;
    }
    Ok(())
}

/// The owners of one blob, read through its key prefix (BE-02): never the
/// other blobs' owner rows.
fn list_owners(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    limit: usize,
) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    let end = owner_prefix_end(key);
    let upper = end.as_ref().map_or(std::ops::Bound::Unbounded, |end| {
        std::ops::Bound::Excluded(end.as_slice())
    });
    let mut values = Vec::new();
    for row in
        table.range::<&[u8]>((std::ops::Bound::Included(key.as_bytes().as_slice()), upper))?
    {
        let (k, v) = row?;
        if decode_owner_key(k.value())?.0 != key {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        values.push(decode_owner(key, v.value())?);
        if values.len() == limit {
            break;
        }
    }
    Ok(values)
}
/// The lease index key of one blob's lease.
fn lease_blob_key(key: PhysicalBlobKey, token: PhysicalBlobLeaseToken) -> [u8; 48] {
    let mut out = [0_u8; 48];
    out[..32].copy_from_slice(key.as_bytes());
    out[32..].copy_from_slice(token.as_bytes());
    out
}

/// The lease index key of a lease that expires at `expires_at_ms`.
fn lease_expiry_key(expires_at_ms: u64, token: PhysicalBlobLeaseToken) -> [u8; 24] {
    let mut out = [0_u8; 24];
    out[..8].copy_from_slice(&expires_at_ms.to_be_bytes());
    out[8..].copy_from_slice(token.as_bytes());
    out
}

/// The token an index key ends with, after `prefix` bytes.
fn indexed_token(
    key: &[u8],
    prefix: usize,
) -> Result<PhysicalBlobLeaseToken, PhysicalBlobStoreError> {
    decode_lease_key(
        key.get(prefix..)
            .ok_or(PhysicalBlobStoreError::InvalidRecord)?,
    )
}

/// Writes one lease row and its two index rows. Every lease write goes through here or
/// [`remove_lease_row`].
fn put_lease_row(
    write: &redb::WriteTransaction,
    lease: &PhysicalBlobLease,
) -> Result<(), PhysicalBlobStoreError> {
    let value = encode_lease(lease)?;
    remove_lease_row(write, lease.token)?;
    write
        .open_table(LEASES)?
        .insert(lease_key(lease.token).as_slice(), value.as_slice())?;
    index_lease(write, lease)
}

fn index_lease(
    write: &redb::WriteTransaction,
    lease: &PhysicalBlobLease,
) -> Result<(), PhysicalBlobStoreError> {
    write.open_table(LEASE_BLOBS)?.insert(
        lease_blob_key(lease.key, lease.token).as_slice(),
        [].as_slice(),
    )?;
    write.open_table(LEASE_EXPIRIES)?.insert(
        lease_expiry_key(lease.expires_at_ms, lease.token).as_slice(),
        [].as_slice(),
    )?;
    Ok(())
}

/// Removes one lease row, if there is one, and its index rows.
pub(super) fn remove_lease_row(
    write: &redb::WriteTransaction,
    token: PhysicalBlobLeaseToken,
) -> Result<(), PhysicalBlobStoreError> {
    let mut leases = write.open_table(LEASES)?;
    let old = leases
        .remove(lease_key(token).as_slice())?
        .map(|old| decode_lease(token, old.value()))
        .transpose()?;
    drop(leases);
    if let Some(old) = old {
        write
            .open_table(LEASE_BLOBS)?
            .remove(lease_blob_key(old.key, token).as_slice())?;
        write
            .open_table(LEASE_EXPIRIES)?
            .remove(lease_expiry_key(old.expires_at_ms, token).as_slice())?;
    }
    Ok(())
}

/// Derives both lease indexes again when they do not hold one row per lease: they are missing,
/// or a build that does not keep them wrote the leases. Three row counts otherwise. A lease row
/// that does not decode fails the operation; the next open drops it.
pub(super) fn ensure_lease_index_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), PhysicalBlobStoreError> {
    let rows = write.open_table(LEASES)?.len()?;
    let by_blob = write.open_table(LEASE_BLOBS)?.len()?;
    let by_expiry = write.open_table(LEASE_EXPIRIES)?.len()?;
    if by_blob == rows && by_expiry == rows {
        return Ok(());
    }
    write.delete_table(LEASE_BLOBS)?;
    write.delete_table(LEASE_EXPIRIES)?;
    write.open_table(LEASE_BLOBS)?;
    write.open_table(LEASE_EXPIRIES)?;
    let leases = write.open_table(LEASES)?;
    for row in leases.iter()? {
        let (key, value) = row?;
        index_lease(
            write,
            &decode_lease(decode_lease_key(key.value())?, value.value())?,
        )?;
    }
    Ok(())
}

/// Every lease row of one blob, expired ones included, read through the blob index: never the
/// other blobs' leases.
pub(super) fn blob_leases_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
) -> Result<Vec<PhysicalBlobLease>, PhysicalBlobStoreError> {
    ensure_lease_index_in_write(write)?;
    let leases = write.open_table(LEASES)?;
    let index = write.open_table(LEASE_BLOBS)?;
    let start = lease_blob_key(key, PhysicalBlobLeaseToken::from_bytes([0; 16]));
    let end = lease_blob_key(key, PhysicalBlobLeaseToken::from_bytes([u8::MAX; 16]));
    let mut found = Vec::new();
    for row in index.range::<&[u8]>(start.as_slice()..=end.as_slice())? {
        let (index_key, _) = row?;
        let lease = indexed_lease(&leases, indexed_token(index_key.value(), 32)?)?;
        if lease.key != key {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        found.push(lease);
    }
    Ok(found)
}

/// Every lease row expired at `lease_now_ms`, read through the expiry index: never a live one.
pub(super) fn expired_leases_in_write(
    write: &redb::WriteTransaction,
    lease_now_ms: u64,
) -> Result<Vec<PhysicalBlobLease>, PhysicalBlobStoreError> {
    ensure_lease_index_in_write(write)?;
    let leases = write.open_table(LEASES)?;
    let index = write.open_table(LEASE_EXPIRIES)?;
    let end = lease_expiry_key(
        lease_now_ms,
        PhysicalBlobLeaseToken::from_bytes([u8::MAX; 16]),
    );
    let mut found = Vec::new();
    for row in index.range::<&[u8]>(..=end.as_slice())? {
        let (index_key, _) = row?;
        let lease = indexed_lease(&leases, indexed_token(index_key.value(), 8)?)?;
        if lease.expires_at_ms > lease_now_ms {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        found.push(lease);
    }
    Ok(found)
}

/// The lease row an index row names.
fn indexed_lease(
    leases: &impl ReadableTable<&'static [u8], &'static [u8]>,
    token: PhysicalBlobLeaseToken,
) -> Result<PhysicalBlobLease, PhysicalBlobStoreError> {
    let value = leases
        .get(lease_key(token).as_slice())?
        .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    decode_lease(token, value.value())
}
pub(super) fn owner_count(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
) -> Result<usize, PhysicalBlobStoreError> {
    Ok(list_owners(table, key, MAX_PHYSICAL_BLOB_OWNERS)?.len())
}
pub(super) fn active_lease_count_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    now_ms: u64,
) -> Result<usize, PhysicalBlobStoreError> {
    Ok(blob_leases_in_write(write, key)?
        .iter()
        .filter(|lease| lease.expires_at_ms > now_ms)
        .count())
}
pub(super) fn physical_lease_set_is_compatible(leases: &[PhysicalBlobLease]) -> bool {
    let mut by_scope = BTreeMap::<PhysicalBlobLeaseScope, (usize, usize)>::new();
    for lease in leases {
        let entry = by_scope.entry(lease.scope).or_default();
        entry.0 += 1;
        entry.1 += usize::from(lease.kind != PhysicalBlobLeaseKind::Serve);
    }
    by_scope
        .values()
        .all(|(total, writers)| *writers == 0 || (*writers == 1 && *total == 1))
}
pub(super) fn validate_binding(
    key: PhysicalBlobKey,
    bytes: u64,
) -> Result<(), PhysicalBlobStoreError> {
    if key.as_bytes() == &[0; 32] || bytes == 0 {
        return Err(PhysicalBlobStoreError::InvalidBinding);
    }
    Ok(())
}
pub(super) fn validate_owner(owner: &PhysicalBlobOwner) -> Result<(), PhysicalBlobStoreError> {
    match &owner.kind {
        PhysicalBlobOwnerKind::Content(content_id)
        | PhysicalBlobOwnerKind::ScopedAttachment(content_id)
        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
        | PhysicalBlobOwnerKind::ScopedAttachmentMirror(content_id)
            if content_id.as_bytes() != &[0; 32] =>
        {
            Ok(())
        }
        _ => Err(PhysicalBlobStoreError::InvalidRecord),
    }
}
pub(super) fn validate_record(record: &PhysicalBlobRecord) -> Result<(), PhysicalBlobStoreError> {
    validate_binding(record.key, record.exact_bytes)?;
    if record.revision == 0
        || record.last_used_at_ms == 0
        || record
            .eligible_after_ms
            .is_some_and(|at| at < record.last_used_at_ms || at < record.retain_until_ms)
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
}
pub(super) fn validate_lease(lease: &PhysicalBlobLease) -> Result<(), PhysicalBlobStoreError> {
    validate_binding(lease.key, lease.exact_bytes)?;
    validate_token(lease.token.as_bytes())?;
    match lease.scope {
        PhysicalBlobLeaseScope::Content(content_id)
        | PhysicalBlobLeaseScope::ScopedAttachment(content_id)
            if content_id.as_bytes() != &[0; 32] => {}
        _ => return Err(PhysicalBlobStoreError::InvalidRecord),
    }
    if lease.expires_at_ms <= lease.acquired_at_ms
        || lease.expires_at_ms - lease.acquired_at_ms > MAX_PHYSICAL_BLOB_LEASE_TTL_MS
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
}
fn validate_token(token: &[u8; 16]) -> Result<(), PhysicalBlobStoreError> {
    if token == &[0; 16] {
        Err(PhysicalBlobStoreError::InvalidToken)
    } else {
        Ok(())
    }
}
pub(super) fn validate_time(value: u64) -> Result<(), PhysicalBlobStoreError> {
    if value == 0 {
        Err(PhysicalBlobStoreError::InvalidTime)
    } else {
        Ok(())
    }
}
fn validate_owner_list_limit(limit: usize) -> Result<(), PhysicalBlobStoreError> {
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_OWNERS {
        Err(PhysicalBlobStoreError::InvalidLimit)
    } else {
        Ok(())
    }
}
fn require_record_binding(
    record: &PhysicalBlobRecord,
    bytes: u64,
) -> Result<(), PhysicalBlobStoreError> {
    if record.exact_bytes == bytes {
        Ok(())
    } else {
        Err(PhysicalBlobStoreError::HashSizeConflict)
    }
}
/// The wall time a write stamps on `record`: `now_ms`, or the record's last use when that is
/// later. A lease write can lose the race for redb's order to a later reading (a serve's
/// release and heartbeat read the clock outside the admission lock); and a device whose clock
/// once ran ahead stamped a last use the clock reaches only later (D5). Refusing either would
/// stop content GC and every re-download of the content for good; recency still only moves
/// forward.
fn use_time(record: &PhysicalBlobRecord, now_ms: u64) -> u64 {
    now_ms.max(record.last_used_at_ms)
}

pub(super) fn grace_after(now_ms: u64) -> Result<u64, PhysicalBlobStoreError> {
    now_ms
        .checked_add(PHYSICAL_BLOB_GC_GRACE_MS)
        .ok_or(PhysicalBlobStoreError::InvalidTime)
}
pub(super) fn next_revision(revision: u64) -> Result<u64, PhysicalBlobStoreError> {
    revision
        .checked_add(1)
        .ok_or(PhysicalBlobStoreError::RevisionOverflow)
}
