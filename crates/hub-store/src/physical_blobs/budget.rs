//! The content storage budget (reviewer finding R-STORE-2): what the blobs
//! this device holds add up to, and the eviction that keeps them within it.
//!
//! A held blob is the user's own content (a DM file, [`PhysicalBlobOwnerKind::Content`],
//! or a Space upload the account authored, [`PhysicalBlobOwnerKind::ScopedAttachment`]),
//! or an explicitly retained mirror [`PhysicalBlobOwnerKind::ScopedAttachmentMirror`],
//! a copy of someone else's file ([`PhysicalBlobOwnerKind::ScopedAttachmentCopy`]
//! only), or pending (held by an operation in flight alone). Only a copy is
//! ever evicted, the least recently used first and never while a lease holds
//! it: its copy owners go and, since nothing holds it, it is due for the next
//! collection at once, without the grace an ordinary release waits (R-STORE-6).
//! Own content is always accepted; when it alone exceeds the budget the status
//! says storage is full.

use std::collections::{BTreeMap, BTreeSet};

use redb::ReadableTable;

use super::{
    LEASES, OWNERS, RECORDS,
    codec::{
        decode_lease, decode_lease_key, decode_owner, decode_owner_key, decode_record,
        decode_record_key, encode_record, record_key,
    },
    model::{PhysicalBlobKey, PhysicalBlobOwnerKind, PhysicalBlobRecord, PhysicalBlobStoreError},
    transaction::{next_revision, validate_record, validate_time},
};
use crate::{StorageBudgetStatus, StoreError, store_health::CONTENT_STORAGE_FREE_RESERVE_BYTES};

/// Where the byte budget comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageBudget {
    Fixed(u64),
    /// What the held blobs and those due for collection now take, plus this
    /// much free space on the data folder's volume, less
    /// [`CONTENT_STORAGE_FREE_RESERVE_BYTES`]: the store may fill the disk up to
    /// that reserve. A blob still in its collection grace stays on disk, so it
    /// counts as used (R-STORE-6).
    FreeSpace(u64),
}

impl StorageBudget {
    fn bytes(self, usage: &StorageUsage) -> u64 {
        match self {
            Self::Fixed(bytes) => bytes,
            Self::FreeSpace(free) => usage
                .held_bytes()
                .saturating_add(usage.due_bytes)
                .saturating_add(free)
                .saturating_sub(CONTENT_STORAGE_FREE_RESERVE_BYTES),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct StorageUsage {
    own_bytes: u64,
    cache_bytes: u64,
    pending_bytes: u64,
    /// Blobs nothing holds any more whose collection is due now: the next
    /// collection frees their bytes.
    due_bytes: u64,
}

impl StorageUsage {
    fn held_bytes(&self) -> u64 {
        self.own_bytes
            .saturating_add(self.cache_bytes)
            .saturating_add(self.pending_bytes)
    }

    fn status(&self, budget_bytes: u64) -> StorageBudgetStatus {
        StorageBudgetStatus {
            budget_bytes,
            own_bytes: self.own_bytes,
            cache_bytes: self.cache_bytes,
            pending_bytes: self.pending_bytes,
            full: self.own_bytes.saturating_add(self.pending_bytes) > budget_bytes,
        }
    }
}

/// A copy no lease holds: what eviction may release, with the stored keys of
/// its copy owners.
struct EvictableCopy {
    record: PhysicalBlobRecord,
    owner_keys: Vec<Vec<u8>>,
}

#[derive(Default)]
struct Holders {
    own: bool,
    copy_keys: Vec<Vec<u8>>,
}

/// One pass over the records, owners and leases.
fn scan(
    records: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    leases: &impl ReadableTable<&'static [u8], &'static [u8]>,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<(StorageUsage, Vec<EvictableCopy>), PhysicalBlobStoreError> {
    let mut holders = BTreeMap::<PhysicalBlobKey, Holders>::new();
    for row in owners.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (blob, _) = decode_owner_key(key.value())?;
        let entry = holders.entry(blob).or_default();
        match decode_owner(blob, value.value())?.kind {
            PhysicalBlobOwnerKind::Content(_)
            | PhysicalBlobOwnerKind::ScopedAttachment(_)
            | PhysicalBlobOwnerKind::ScopedAttachmentMirror(_) => {
                entry.own = true;
            }
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(_) => {
                entry.copy_keys.push(key.value().to_vec());
            }
        }
    }
    let mut leased = BTreeSet::new();
    for row in leases.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if lease.expires_at_ms > lease_now_ms {
            leased.insert(lease.key);
        }
    }
    let mut usage = StorageUsage::default();
    let mut evictable = Vec::new();
    for row in records.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let record = decode_record(decode_record_key(key.value())?, value.value())?;
        let bytes = record.exact_bytes;
        let total = if let Some(eligible_after_ms) = record.eligible_after_ms {
            if eligible_after_ms > now_ms {
                continue;
            }
            &mut usage.due_bytes
        } else {
            match holders.remove(&record.key) {
                Some(held) if held.own => &mut usage.own_bytes,
                Some(held) if !held.copy_keys.is_empty() => {
                    if !leased.contains(&record.key) {
                        evictable.push(EvictableCopy {
                            record,
                            owner_keys: held.copy_keys,
                        });
                    }
                    &mut usage.cache_bytes
                }
                _ => &mut usage.pending_bytes,
            }
        };
        *total = total.saturating_add(bytes);
    }
    Ok((usage, evictable))
}

pub(crate) fn status_in_read(
    read: &redb::ReadTransaction,
    budget: StorageBudget,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<StorageBudgetStatus, PhysicalBlobStoreError> {
    let (usage, _) = scan(
        &read.open_table(RECORDS).map_err(StoreError::from)?,
        &read.open_table(OWNERS).map_err(StoreError::from)?,
        &read.open_table(LEASES).map_err(StoreError::from)?,
        now_ms,
        lease_now_ms,
    )?;
    Ok(usage.status(budget.bytes(&usage)))
}

/// Releases copies, the least recently used first, until what is held fits
/// `budget`; `keep` is never released. Own and pending blobs are never
/// touched, so the result may still be over budget, and then says storage is
/// full.
pub(crate) fn enforce_in_write(
    write: &redb::WriteTransaction,
    budget: StorageBudget,
    now_ms: u64,
    lease_now_ms: u64,
    keep: Option<PhysicalBlobKey>,
) -> Result<StorageBudgetStatus, PhysicalBlobStoreError> {
    validate_time(now_ms)?;
    let (mut usage, mut evictable) = scan(
        &write.open_table(RECORDS).map_err(StoreError::from)?,
        &write.open_table(OWNERS).map_err(StoreError::from)?,
        &write.open_table(LEASES).map_err(StoreError::from)?,
        now_ms,
        lease_now_ms,
    )?;
    let budget_bytes = budget.bytes(&usage);
    if usage.held_bytes() <= budget_bytes {
        return Ok(usage.status(budget_bytes));
    }
    evictable.sort_by_key(|copy| (copy.record.last_used_at_ms, copy.record.key));
    let mut owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let mut records = write.open_table(RECORDS).map_err(StoreError::from)?;
    for copy in evictable {
        if usage.held_bytes() <= budget_bytes {
            break;
        }
        if Some(copy.record.key) == keep {
            continue;
        }
        for owner_key in &copy.owner_keys {
            let raw = owners
                .get(owner_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(super::PhysicalBlobStoreError::InvalidRecord)?;
            let (blob, _) = super::codec::decode_owner_key(owner_key)?;
            let owner = super::codec::decode_owner(blob, raw.value())?;
            drop(raw);
            owners
                .remove(owner_key.as_slice())
                .map_err(StoreError::from)?;
            super::owner_locator_index::removed_in_write(write, blob, &owner)?;
        }
        let mut record = copy.record;
        let effective_now_ms = now_ms.max(record.last_used_at_ms);
        record.serve_class = None;
        record.revision = next_revision(record.revision)?;
        record.last_used_at_ms = effective_now_ms;
        // Nothing holds an evicted copy, so it skips the collection grace.
        let eligible_after_ms = effective_now_ms.max(record.retain_until_ms);
        record.eligible_after_ms = Some(eligible_after_ms);
        validate_record(&record)?;
        records
            .insert(
                record_key(record.key).as_slice(),
                encode_record(&record)?.as_slice(),
            )
            .map_err(StoreError::from)?;
        usage.cache_bytes = usage.cache_bytes.saturating_sub(record.exact_bytes);
        if eligible_after_ms <= now_ms {
            usage.due_bytes = usage.due_bytes.saturating_add(record.exact_bytes);
        }
    }
    Ok(usage.status(budget_bytes))
}

/// Writes one held record and its owner directly, for tests that need more
/// blobs than the one-at-a-time calls can create quickly.
#[cfg(test)]
pub(crate) fn seed_held_in_write(
    write: &redb::WriteTransaction,
    key: PhysicalBlobKey,
    exact_bytes: u64,
    owner: &super::PhysicalBlobOwner,
    last_used_at_ms: u64,
) -> Result<(), PhysicalBlobStoreError> {
    let record = PhysicalBlobRecord {
        key,
        exact_bytes,
        serve_class: super::transaction::owner_serve_class(owner),
        revision: 1,
        retain_until_ms: 0,
        eligible_after_ms: None,
        last_used_at_ms,
    };
    validate_record(&record)?;
    write
        .open_table(RECORDS)
        .map_err(StoreError::from)?
        .insert(
            record_key(key).as_slice(),
            encode_record(&record)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(OWNERS)
        .map_err(StoreError::from)?
        .insert(
            super::codec::owner_key(key, owner)?.as_slice(),
            super::codec::encode_owner(key, owner)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    super::owner_locator_index::inserted_in_write(write, key, owner)?;
    Ok(())
}
