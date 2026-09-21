use std::collections::BTreeMap;

use hub_core::ids::ContentId;
use redb::{ReadableTable, ReadableTableMetadata};

use super::{
    GC_CLAIMS, LEASES, OWNERS, RECORDS,
    codec::{
        claim_key, decode_lease, decode_lease_key, decode_owner, decode_owner_key, decode_record,
        decode_record_key, encode_lease, encode_owner, encode_record, lease_key, owner_key,
        owner_locator, record_key, space_attachment_pin_owner_key,
    },
    model::{
        MAX_PHYSICAL_BLOB_BYTES_TOTAL, MAX_PHYSICAL_BLOB_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_LEASES,
        MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_OWNERS, MAX_PHYSICAL_BLOB_RECORDS,
        PHYSICAL_BLOB_GC_GRACE_MS, PhysicalBlobApply, PhysicalBlobKey, PhysicalBlobLease,
        PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner,
        PhysicalBlobOwnerKind, PhysicalBlobRecord, PhysicalBlobServeClass, PhysicalBlobStoreError,
    },
};
use crate::StoreError;

pub(crate) use super::gc::{
    candidates_in_read, claim_in_write, claimed_keys_in_write, claims_in_read,
    complete_claim_in_write, read_claim_in_write, release_claim_in_write,
};

pub(crate) fn get_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
    let table = read.open_table(RECORDS).map_err(StoreError::from)?;
    table
        .get(record_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_record(key, value.value()))
        .transpose()
}

pub(crate) fn get_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
    let table = write.open_table(RECORDS).map_err(StoreError::from)?;
    table
        .get(record_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_record(key, value.value()))
        .transpose()
}

pub(crate) fn owners_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
    limit: usize,
) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let table = read.open_table(OWNERS).map_err(StoreError::from)?;
    list_owners(&table, key, limit)
}
pub(crate) fn content_owner_bindings_in_read(
    read: &redb::ReadTransaction,
    limit: usize,
) -> Result<Vec<(ContentId, PhysicalBlobKey, u64)>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    let mut bindings = Vec::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (stored_key, value) = row.map_err(StoreError::from)?;
        let (key, _) = decode_owner_key(stored_key.value())?;
        let owner = decode_owner(key, value.value())?;
        if owner_key(key, &owner)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if let PhysicalBlobOwnerKind::Content(content_id) = owner.kind {
            if bindings.len() >= limit {
                return Err(PhysicalBlobStoreError::OwnerQuota);
            }
            let record =
                read_record(&records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
            bindings.push((content_id, key, record.exact_bytes));
        }
    }
    bindings.sort_by_key(|(content_id, _, _)| *content_id);
    Ok(bindings)
}
pub(crate) fn branding_owner_bindings_in_read(
    read: &redb::ReadTransaction,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    branding_owner_bindings(&owners, &records, limit)
}
pub(crate) fn branding_owner_bindings_in_write(
    write: &redb::WriteTransaction,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    branding_owner_bindings(&owners, &records, limit)
}

fn branding_owner_bindings<T, U>(
    owners: &T,
    records: &U,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
    U: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut bindings = Vec::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (stored_key, value) = row.map_err(StoreError::from)?;
        let (key, _) = decode_owner_key(stored_key.value())?;
        let owner = decode_owner(key, value.value())?;
        if owner_key(key, &owner)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if matches!(
            owner.kind,
            PhysicalBlobOwnerKind::BrandingPreparation { .. }
                | PhysicalBlobOwnerKind::BrandingPin { .. }
        ) {
            if bindings.len() >= limit {
                return Err(PhysicalBlobStoreError::OwnerQuota);
            }
            let record = read_record(records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
            bindings.push((key, record.exact_bytes, owner));
        }
    }
    Ok(bindings)
}

pub(crate) fn effective_now_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    requested_now_ms: u64,
) -> Result<u64, PhysicalBlobStoreError> {
    validate_time(requested_now_ms)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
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
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let Some(value) = owners
        .get(exact_owner_key.as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(false);
    };
    Ok(decode_owner(key, value.value())? == *owner)
}

pub(crate) fn space_attachment_pin_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
    attachment_id: hub_core::ids::RoomAttachmentId,
) -> Result<Option<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    space_attachment_pin(&owners, key, attachment_id)
}

pub(crate) fn space_attachment_pin_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    attachment_id: hub_core::ids::RoomAttachmentId,
) -> Result<Option<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    space_attachment_pin(&owners, key, attachment_id)
}

fn space_attachment_pin(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    attachment_id: hub_core::ids::RoomAttachmentId,
) -> Result<Option<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    let expected_key = space_attachment_pin_owner_key(key, attachment_id);
    let Some(value) = owners
        .get(expected_key.as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(None);
    };
    let owner = decode_owner(key, value.value())?;
    if owner_key(key, &owner)? != expected_key
        || !matches!(
            owner.kind,
            PhysicalBlobOwnerKind::SpaceAttachmentPin {
                attachment_id: stored,
                ..
            } if stored == attachment_id
        )
    {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(Some(owner))
}

pub(crate) fn has_gc_claim_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
) -> Result<bool, PhysicalBlobStoreError> {
    Ok(read
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

pub(crate) fn leases_in_read(
    read: &redb::ReadTransaction,
    key: PhysicalBlobKey,
    now_ms: u64,
    limit: usize,
) -> Result<Vec<PhysicalBlobLease>, PhysicalBlobStoreError> {
    validate_time(now_ms)?;
    validate_lease_list_limit(limit)?;
    let table = read.open_table(LEASES).map_err(StoreError::from)?;
    list_leases(&table, key, now_ms, limit)
}

pub(crate) fn add_owner_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: PhysicalBlobOwner,
    now_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_owner_binding(key, exact_bytes, &owner)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let current = read_record(&records, key)?;
    if let Some(record) = &current {
        require_record_binding(record, exact_bytes)?;
        require_monotonic(record, now_ms)?;
    }
    let claims = write.open_table(GC_CLAIMS).map_err(StoreError::from)?;
    if claims
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let (_, stored_serve_class) = validate_owner_state(&owners, key, current.as_ref())?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    validate_lease_rows(&leases, key, current.is_some())?;
    drop(leases);
    let candidate_serve_class = owner_serve_class(&owner);
    if stored_serve_class.is_some()
        && candidate_serve_class.is_some()
        && stored_serve_class != candidate_serve_class
    {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    let exact_owner_key = owner_key(key, &owner)?;
    if let Some(value) = owners
        .get(exact_owner_key.as_slice())
        .map_err(StoreError::from)?
    {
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
    let locator = owner_locator(&owner)?;
    for row in owners.iter().map_err(StoreError::from)? {
        let (existing_key, value) = row.map_err(StoreError::from)?;
        let (existing_blob, existing_locator) = decode_owner_key(existing_key.value())?;
        let existing = decode_owner(existing_blob, value.value())?;
        if owner_key(existing_blob, &existing)? != existing_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if existing_locator == locator {
            return Err(PhysicalBlobStoreError::OwnerConflict);
        }
    }
    if owners.len().map_err(StoreError::from)?
        >= u64::try_from(MAX_PHYSICAL_BLOB_OWNERS).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::OwnerQuota);
    }
    if current.is_none() {
        preflight_new_record(&records, exact_bytes)?;
    }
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
        .open_table(OWNERS)
        .map_err(StoreError::from)?
        .insert(exact_owner_key.as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok((
        record,
        if existed {
            PhysicalBlobApply::Updated
        } else {
            PhysicalBlobApply::Inserted
        },
    ))
}

fn owner_state(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    excluding: Option<&[u8]>,
) -> Result<(usize, Option<PhysicalBlobServeClass>), PhysicalBlobStoreError> {
    let mut count = 0_usize;
    let mut class = None;
    for row in owners.iter().map_err(StoreError::from)? {
        let (stored_key, value) = row.map_err(StoreError::from)?;
        let (existing_key, _) = decode_owner_key(stored_key.value())?;
        if existing_key != key {
            continue;
        }
        let existing = decode_owner(existing_key, value.value())?;
        if owner_key(existing_key, &existing)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if existing_key == key && excluding != Some(stored_key.value()) {
            count = count
                .checked_add(1)
                .ok_or(PhysicalBlobStoreError::OwnerQuota)?;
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

fn validate_lease_rows(
    leases: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    record_exists: bool,
) -> Result<(), PhysicalBlobStoreError> {
    if !record_exists && !all_lease_tokens(leases, key)?.is_empty() {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(())
}

pub(super) fn owner_serve_class(owner: &PhysicalBlobOwner) -> Option<PhysicalBlobServeClass> {
    match &owner.kind {
        PhysicalBlobOwnerKind::Content(_) | PhysicalBlobOwnerKind::BrandingPin { .. } => {
            Some(PhysicalBlobServeClass::Generic)
        }
        // ADR 0055 plan slice S23b2: a scoped attachment is the same kind of
        // multi-recipient, room-scoped blob a legacy Space attachment is --
        // retained on behalf of a channel rather than a single content-DM
        // recipient -- and decision 21 already anticipates a later slice
        // (S23c) serving it to other channel members the same way. Reusing
        // `Space` here rather than inventing a third serve class keeps that
        // later slice from having to teach every `Space`-serve-class
        // consumer about a second, functionally identical class first.
        PhysicalBlobOwnerKind::SpaceAttachmentPin { .. }
        | PhysicalBlobOwnerKind::ScopedAttachment(_) => Some(PhysicalBlobServeClass::Space),
        PhysicalBlobOwnerKind::BrandingPreparation { .. }
        | PhysicalBlobOwnerKind::SpaceAttachmentPreparation { .. } => None,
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

pub(crate) fn replace_exact_owner_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    old_owner: &PhysicalBlobOwner,
    new_owner: PhysicalBlobOwner,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
    if old_owner == &new_owner || !has_exact_owner_in_write(write, key, old_owner)? {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    remove_owner_in_write(write, key, exact_bytes, old_owner, now_ms, lease_now_ms)?;
    let (record, _) = add_owner_in_write(write, key, exact_bytes, new_owner, now_ms)?;
    Ok(record)
}

pub(crate) fn require_no_active_leases_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    now_ms: u64,
) -> Result<(), PhysicalBlobStoreError> {
    validate_time(now_ms)?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    if active_lease_count(&leases, key, now_ms)? != 0 {
        return Err(PhysicalBlobStoreError::LeaseConflict);
    }
    Ok(())
}

pub(crate) fn space_attachment_tag_is_unowned_in_write(
    write: &redb::WriteTransaction,
    attachment_id: hub_core::ids::RoomAttachmentId,
) -> Result<bool, PhysicalBlobStoreError> {
    for (_, _, owner) in space_attachment_owner_bindings_in_write(write, MAX_PHYSICAL_BLOB_OWNERS)?
    {
        let matches_attachment = match owner.kind {
            PhysicalBlobOwnerKind::SpaceAttachmentPreparation {
                attachment_id: existing,
                ..
            }
            | PhysicalBlobOwnerKind::SpaceAttachmentPin {
                attachment_id: existing,
                ..
            } => existing == attachment_id,
            _ => false,
        };
        if matches_attachment {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn space_attachment_owner_bindings_in_write(
    write: &redb::WriteTransaction,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    space_attachment_owner_bindings(&owners, &records, limit)
}

pub(crate) fn space_attachment_owner_bindings_in_read(
    read: &redb::ReadTransaction,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError> {
    validate_owner_list_limit(limit)?;
    let owners = read.open_table(OWNERS).map_err(StoreError::from)?;
    let records = read.open_table(RECORDS).map_err(StoreError::from)?;
    space_attachment_owner_bindings(&owners, &records, limit)
}

fn space_attachment_owner_bindings<T, U>(
    owners: &T,
    records: &U,
    limit: usize,
) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
    U: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut bindings = Vec::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (stored_key, value) = row.map_err(StoreError::from)?;
        let (key, _) = decode_owner_key(stored_key.value())?;
        let owner = decode_owner(key, value.value())?;
        if owner_key(key, &owner)? != stored_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if matches!(
            owner.kind,
            PhysicalBlobOwnerKind::SpaceAttachmentPreparation { .. }
                | PhysicalBlobOwnerKind::SpaceAttachmentPin { .. }
        ) {
            if bindings.len() >= limit {
                return Err(PhysicalBlobStoreError::OwnerQuota);
            }
            let record = read_record(records, key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
            bindings.push((key, record.exact_bytes, owner));
        }
    }
    Ok(bindings)
}

pub(crate) fn admit_unowned_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    now_ms: u64,
) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
    validate_binding(key, exact_bytes)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let current = read_record(&records, key)?;
    if let Some(record) = current.as_ref() {
        require_record_binding(record, exact_bytes)?;
        require_monotonic(record, now_ms)?;
    } else {
        preflight_new_record(&records, exact_bytes)?;
    }
    if write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let (owner_count, _) = validate_owner_state(&owners, key, current.as_ref())?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    validate_lease_rows(&leases, key, current.is_some())?;
    let has_lease_rows = !all_lease_tokens(&leases, key)?.is_empty();
    drop(leases);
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
    validate_owner_binding(key, exact_bytes, owner)?;
    validate_time(now_ms)?;
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let current = read_record(&records, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?;
    require_record_binding(&current, exact_bytes)?;
    require_monotonic(&current, now_ms)?;
    let owner_key = owner_key(key, owner)?;
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    validate_owner_state(&owners, key, Some(&current))?;
    let existing = owners
        .get(owner_key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_owner(key, value.value()))
        .transpose()?;
    let Some(existing) = existing else {
        return Ok((current, PhysicalBlobApply::Duplicate));
    };
    if existing != *owner {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    let (remaining, remaining_serve_class) = owner_state(&owners, key, Some(owner_key.as_slice()))?;
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    let active_leases = active_lease_count(&leases, key, lease_now_ms)?;
    drop(leases);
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
    write
        .open_table(OWNERS)
        .map_err(StoreError::from)?
        .remove(owner_key.as_slice())
        .map_err(StoreError::from)?;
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
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let current = read_record(&records, key)?;
    if let Some(record) = current.as_ref() {
        require_record_binding(record, exact_bytes)?;
        require_monotonic(record, now_ms)?;
    } else {
        preflight_new_record(&records, exact_bytes)?;
    }
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    validate_owner_state(&owners, key, current.as_ref())?;
    drop(owners);
    if write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(key).as_slice())
        .map_err(StoreError::from)?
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
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    validate_lease_rows(&leases, key, current.is_some())?;
    let existing = leases
        .get(lease_key(token).as_slice())
        .map_err(StoreError::from)?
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
    let stored_lease_count = leases.len().map_err(StoreError::from)?;
    let active = list_leases(
        &leases,
        key,
        lease_now_ms,
        MAX_PHYSICAL_BLOB_LEASES_PER_BLOB,
    )?;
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
    let lease_value = encode_lease(&lease)?;
    super::gc::apply_expired_lease_prune_in_write(write, prune)?;
    write
        .open_table(RECORDS)
        .map_err(StoreError::from)?
        .insert(record_key(key).as_slice(), record_value.as_slice())
        .map_err(StoreError::from)?;
    write
        .open_table(LEASES)
        .map_err(StoreError::from)?
        .insert(lease_key(token).as_slice(), lease_value.as_slice())
        .map_err(StoreError::from)?;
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
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    let existing = leases
        .get(lease_key(token).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_lease(token, value.value()))
        .transpose()?;
    let Some(lease) = existing else {
        return Err(PhysicalBlobStoreError::RecordMissing);
    };
    if write
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(lease.key).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let current = read_record(&records, lease.key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    require_record_binding(&current, lease.exact_bytes)?;
    require_monotonic(&current, now_ms)?;
    let active_after = active_lease_count(&leases, lease.key, lease_now_ms)?
        .checked_sub((lease.expires_at_ms > lease_now_ms) as usize)
        .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let owner_count = owner_count(&owners, lease.key)?;
    drop(owners);
    drop(leases);
    drop(records);
    let mut record = current;
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    if owner_count == 0 && active_after == 0 {
        record.eligible_after_ms = Some(grace_after(now_ms)?.max(record.retain_until_ms));
    }
    write_record(write, &record)?;
    write
        .open_table(LEASES)
        .map_err(StoreError::from)?
        .remove(lease_key(token).as_slice())
        .map_err(StoreError::from)?;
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
    let leases = write.open_table(LEASES).map_err(StoreError::from)?;
    let mut lease = leases
        .get(lease_key(token).as_slice())
        .map_err(StoreError::from)?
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
        .open_table(GC_CLAIMS)
        .map_err(StoreError::from)?
        .get(claim_key(lease.key).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(PhysicalBlobStoreError::ClaimConflict);
    }
    if expires_at_ms <= lease.expires_at_ms {
        return Ok((lease, PhysicalBlobApply::Duplicate));
    }
    let records = write.open_table(RECORDS).map_err(StoreError::from)?;
    let mut record =
        read_record(&records, lease.key)?.ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    require_record_binding(&record, lease.exact_bytes)?;
    require_monotonic(&record, now_ms)?;
    lease.acquired_at_ms = lease_now_ms;
    lease.expires_at_ms = expires_at_ms;
    record.revision = next_revision(record.revision)?;
    record.eligible_after_ms = None;
    record.last_used_at_ms = now_ms;
    validate_record(&record)?;
    validate_lease(&lease)?;
    let record_value = encode_record(&record)?;
    let lease_value = encode_lease(&lease)?;
    drop(records);
    drop(leases);
    write
        .open_table(RECORDS)
        .map_err(StoreError::from)?
        .insert(record_key(record.key).as_slice(), record_value.as_slice())
        .map_err(StoreError::from)?;
    write
        .open_table(LEASES)
        .map_err(StoreError::from)?
        .insert(lease_key(token).as_slice(), lease_value.as_slice())
        .map_err(StoreError::from)?;
    Ok((lease, PhysicalBlobApply::Updated))
}

pub(super) fn read_record(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
    table
        .get(record_key(key).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_record(key, value.value()))
        .transpose()
}

fn write_record(
    write: &redb::WriteTransaction,
    record: &PhysicalBlobRecord,
) -> Result<(), PhysicalBlobStoreError> {
    validate_record(record)?;
    let value = encode_record(record)?;
    write
        .open_table(RECORDS)
        .map_err(StoreError::from)?
        .insert(record_key(record.key).as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}
fn list_owners(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    limit: usize,
) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
    let mut values = Vec::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        if decode_owner_key(k.value())?.0 == key {
            values.push(decode_owner(key, v.value())?);
            if values.len() == limit {
                break;
            }
        }
    }
    Ok(values)
}
fn list_leases(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    now_ms: u64,
    limit: usize,
) -> Result<Vec<PhysicalBlobLease>, PhysicalBlobStoreError> {
    let mut values = Vec::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let lease = decode_lease(decode_lease_key(k.value())?, v.value())?;
        if lease.key == key && lease.expires_at_ms > now_ms {
            values.push(lease);
            if values.len() == limit {
                break;
            }
        }
    }
    Ok(values)
}
pub(super) fn owner_count(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
) -> Result<usize, PhysicalBlobStoreError> {
    Ok(list_owners(table, key, MAX_PHYSICAL_BLOB_OWNERS)?.len())
}
pub(super) fn active_lease_count(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
    now_ms: u64,
) -> Result<usize, PhysicalBlobStoreError> {
    Ok(list_leases(table, key, now_ms, MAX_PHYSICAL_BLOB_LEASES_PER_BLOB)?.len())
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
pub(super) fn all_lease_tokens(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: PhysicalBlobKey,
) -> Result<Vec<PhysicalBlobLeaseToken>, PhysicalBlobStoreError> {
    let mut tokens = Vec::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let token = decode_lease_key(k.value())?;
        if decode_lease(token, v.value())?.key == key {
            tokens.push(token)
        }
    }
    Ok(tokens)
}
fn preflight_new_record(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    requested: u64,
) -> Result<(), PhysicalBlobStoreError> {
    if table.len().map_err(StoreError::from)?
        >= u64::try_from(MAX_PHYSICAL_BLOB_RECORDS).unwrap_or(u64::MAX)
    {
        return Err(PhysicalBlobStoreError::RecordQuota);
    };
    let mut total = requested;
    for row in table.iter().map_err(StoreError::from)? {
        let (k, v) = row.map_err(StoreError::from)?;
        let record = decode_record(decode_record_key(k.value())?, v.value())?;
        total = total
            .checked_add(record.exact_bytes)
            .ok_or(PhysicalBlobStoreError::ByteQuota)?;
        if total > MAX_PHYSICAL_BLOB_BYTES_TOTAL {
            return Err(PhysicalBlobStoreError::ByteQuota);
        }
    }
    Ok(())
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
        PhysicalBlobOwnerKind::Content(id) if id.as_bytes() != &[0; 32] => Ok(()),
        PhysicalBlobOwnerKind::BrandingPreparation {
            branding_id,
            preparation_id,
        } if branding_id.as_bytes() != &[0; 32] && preparation_id.as_bytes() != &[0; 16] => Ok(()),
        PhysicalBlobOwnerKind::BrandingPin {
            branding_id,
            room_id,
            accepted_room_revision,
            promoted_at_ms,
        } if branding_id.as_bytes() != &[0; 32]
            && room_id.as_bytes() != &[0; 32]
            && *accepted_room_revision != 0
            && *promoted_at_ms != 0 =>
        {
            Ok(())
        }
        PhysicalBlobOwnerKind::SpaceAttachmentPreparation {
            attachment_id,
            descriptor_commitment,
            preparation_id,
        } if attachment_id.as_bytes() != &[0; 32]
            && descriptor_commitment.as_bytes() != &[0; 32]
            && preparation_id.as_bytes() != &[0; 16] =>
        {
            Ok(())
        }
        PhysicalBlobOwnerKind::SpaceAttachmentPin {
            accepted_message_operation_id,
            attachment_id,
            room_id,
            channel_id,
            message_id,
            descriptor_commitment,
            content_id,
            ciphertext_blob_hash,
            ciphertext_bytes,
            promoted_at_ms,
        } if accepted_message_operation_id.as_bytes() != &[0; 32]
            && attachment_id.as_bytes() != &[0; 32]
            && room_id.as_bytes() != &[0; 32]
            && channel_id.as_bytes() != &[0; 32]
            && message_id.as_bytes() != &[0; 32]
            && descriptor_commitment.as_bytes() != &[0; 32]
            && content_id.as_bytes() != &[0; 32]
            && ciphertext_blob_hash.as_bytes() != &[0; 32]
            && *ciphertext_bytes != 0
            && *promoted_at_ms != 0 =>
        {
            Ok(())
        }
        PhysicalBlobOwnerKind::ScopedAttachment(content_id)
            if content_id.as_bytes() != &[0; 32] =>
        {
            Ok(())
        }
        _ => Err(PhysicalBlobStoreError::InvalidRecord),
    }
}
pub(super) fn validate_owner_binding(
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    validate_owner(owner)?;
    if let PhysicalBlobOwnerKind::SpaceAttachmentPin {
        ciphertext_blob_hash,
        ciphertext_bytes,
        ..
    } = &owner.kind
        && (ciphertext_blob_hash.as_bytes() != key.as_bytes() || *ciphertext_bytes != exact_bytes)
    {
        return Err(PhysicalBlobStoreError::InvalidBinding);
    }
    Ok(())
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
        PhysicalBlobLeaseScope::Content(content_id) if content_id.as_bytes() != &[0; 32] => {}
        PhysicalBlobLeaseScope::Branding(branding_id) if branding_id.as_bytes() != &[0; 32] => {}
        PhysicalBlobLeaseScope::SpaceAttachment(attachment_id)
            if attachment_id.as_bytes() != &[0; 32] => {}
        // ADR 0055 plan slice S23c1, owner decision 21.
        PhysicalBlobLeaseScope::ScopedAttachment(content_id)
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
fn validate_lease_list_limit(limit: usize) -> Result<(), PhysicalBlobStoreError> {
    if limit == 0 || limit > MAX_PHYSICAL_BLOB_LEASES_PER_BLOB {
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
fn require_monotonic(
    record: &PhysicalBlobRecord,
    now_ms: u64,
) -> Result<(), PhysicalBlobStoreError> {
    if now_ms < record.last_used_at_ms {
        Err(PhysicalBlobStoreError::InvalidTime)
    } else {
        Ok(())
    }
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
