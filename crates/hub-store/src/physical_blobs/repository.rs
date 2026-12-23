use redb::ReadableDatabase;

use super::{
    model::{
        MAX_PHYSICAL_BLOB_GC_CANDIDATES, PhysicalBlobApply, PhysicalBlobCustody,
        PhysicalBlobGcClaim, PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease,
        PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner,
        PhysicalBlobOwnerKind, PhysicalBlobRecord, PhysicalBlobStoreError, PhysicalBlobTag,
    },
    transaction,
};
use crate::Store;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobLeaseInput {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub token: PhysicalBlobLeaseToken,
    pub scope: PhysicalBlobLeaseScope,
    pub kind: PhysicalBlobLeaseKind,
    pub now_ms: u64,
    pub ttl_ms: u64,
}

/// One blob's owners for [`PhysicalBlobRepository::remove_owners`] to remove,
/// at `now_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobOwnerRemoval {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub owners: Vec<PhysicalBlobOwner>,
    pub now_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobClaimInput {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub record_revision: u64,
    pub token: PhysicalBlobGcClaimToken,
    pub expected_tags: Vec<PhysicalBlobTag>,
    pub now_ms: u64,
}

/// Convenience calls own a transaction; coordinators use `transaction::*_in_write`.
pub struct PhysicalBlobRepository<'store> {
    store: &'store Store,
}
impl<'store> PhysicalBlobRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }
    pub fn get(
        &self,
        key: PhysicalBlobKey,
    ) -> Result<Option<PhysicalBlobRecord>, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        transaction::get_in_read(&read, key)
    }
    pub fn owners(
        &self,
        key: PhysicalBlobKey,
        limit: usize,
    ) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        transaction::owners_in_read(&read, key, limit)
    }
    /// One MVCC snapshot corroborates exact physical size and the requested
    /// owner. This creates no custody and never touches recency/revision.
    pub fn has_exact_owner(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        owner: &PhysicalBlobOwner,
    ) -> Result<bool, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        let record =
            transaction::get_in_read(&read, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?;
        if record.exact_bytes != exact_bytes {
            return Err(PhysicalBlobStoreError::HashSizeConflict);
        }
        Ok(
            transaction::owners_in_read(&read, key, super::MAX_PHYSICAL_BLOB_OWNERS)?
                .iter()
                .any(|current| current == owner),
        )
    }
    /// Every blob this device holds for at least one owner, with its owners'
    /// kinds (test round 1, T38): what the contribution settings count and
    /// evict.
    pub fn custody(&self) -> Result<Vec<PhysicalBlobCustody>, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        transaction::custody_in_read(&read)
    }
    /// One page of [`Self::custody`]: at most `limit` (up to
    /// [`super::MAX_PHYSICAL_BLOB_CUSTODY_PAGE`]) held blobs after `after`, in
    /// key order. The next page starts after the last key of this one; an
    /// empty page ends the walk.
    pub fn custody_page(
        &self,
        after: Option<PhysicalBlobKey>,
        limit: usize,
    ) -> Result<Vec<PhysicalBlobCustody>, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        transaction::custody_page_in_read(&read, after, limit)
    }
    /// Whether this device holds `key` for an owner or a live operation (test
    /// round 1, T38). A record nothing holds any more only waits for
    /// collection: its blob may still be on disk, but it is no longer kept.
    pub fn is_held(&self, key: PhysicalBlobKey) -> Result<bool, PhysicalBlobStoreError> {
        Ok(self
            .get(key)?
            .is_some_and(|record| record.eligible_after_ms.is_none()))
    }
    /// Marks a held blob used at `now_ms`, the recency eviction orders by (test
    /// round 1, T38); `false` when it changed nothing.
    pub fn touch(&self, key: PhysicalBlobKey, now_ms: u64) -> Result<bool, PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let touched = transaction::touch_in_write(&write, key, now_ms)?;
        write.commit()?;
        Ok(touched)
    }
    pub fn candidates(
        &self,
        now: u64,
        limit: usize,
    ) -> Result<Vec<PhysicalBlobRecord>, PhysicalBlobStoreError> {
        if now == 0 {
            return Err(PhysicalBlobStoreError::InvalidTime);
        }
        if limit == 0 || limit > MAX_PHYSICAL_BLOB_GC_CANDIDATES {
            return Err(PhysicalBlobStoreError::InvalidLimit);
        }
        let lease_now = self.store.content_lease_now_ms();
        let write = self.store.database().begin_write()?;
        super::gc::prune_expired_leases_in_write(&write, now, lease_now)?;
        write.commit()?;
        let read = self.store.database().begin_read()?;
        transaction::candidates_in_read(&read, now, lease_now, limit)
    }
    pub fn claims(&self, limit: usize) -> Result<Vec<PhysicalBlobGcClaim>, PhysicalBlobStoreError> {
        let read = self.store.database().begin_read()?;
        transaction::claims_in_read(&read, limit)
    }
    /// Adds `owner` to the blob, then releases copies of other people's files
    /// the least recently used first while the content storage budget is
    /// exceeded (R-STORE-2). The new owner is accepted either way.
    pub fn add_owner(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        owner: PhysicalBlobOwner,
        now: u64,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        self.add_owner_admitted(key, bytes, owner, now, false)
    }
    /// Commits bytes already admitted before GET; they are now on disk, so
    /// free-space admission must not charge that growth a second time.
    pub fn add_owner_reserved(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        owner: PhysicalBlobOwner,
        now: u64,
        reservation: &crate::BlobDownloadReservation,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        if !reservation.covers(self.store, key, bytes) {
            return Err(PhysicalBlobStoreError::StorageFull);
        }
        self.add_owner_admitted(key, bytes, owner, now, true)
    }
    fn add_owner_admitted(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        owner: PhysicalBlobOwner,
        now: u64,
        reserved: bool,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let cache =
            !reserved && matches!(owner.kind, PhysicalBlobOwnerKind::ScopedAttachmentCopy(_));
        let result = transaction::add_owner_in_write(&write, key, bytes, owner, now)?;
        let after = if result.1 != PhysicalBlobApply::Duplicate {
            match self.store.make_room_in_write(
                &write,
                if reserved { 0 } else { bytes },
                result.0.last_used_at_ms,
                Some(key),
                cache,
            ) {
                Ok(after) => after,
                Err(PhysicalBlobStoreError::StorageFull) => {
                    drop(write);
                    self.store
                        .reclaim_refused_copy(bytes, result.0.last_used_at_ms, key)?;
                    return Err(PhysicalBlobStoreError::StorageFull);
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        write.commit()?;
        self.store.note_budget_commit(after);
        Ok(result)
    }
    pub fn remove_owner(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        owner: &PhysicalBlobOwner,
        now: u64,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let result = transaction::remove_owner_in_write(
            &write,
            key,
            bytes,
            owner,
            now,
            self.store.content_lease_now_ms(),
        )?;
        write.commit()?;
        Ok(result)
    }

    /// [`Self::remove_owner`] for every owner of every removal, in one write
    /// transaction (review R4-A-01): a pass over many copies costs one commit
    /// per batch, not one per copy. An owner already gone, or a blob this
    /// store no longer records, is nothing to remove; a blob used after
    /// `now_ms` is released at its last use. Any other refusal
    /// commits nothing: the caller retries the removals one at a time to find
    /// the one refused.
    pub fn remove_owners(
        &self,
        removals: &[PhysicalBlobOwnerRemoval],
    ) -> Result<(), PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let lease_now_ms = self.store.content_lease_now_ms();
        for removal in removals {
            let record = transaction::read_record(&write.open_table(super::RECORDS)?, removal.key)?;
            let Some(record) = record else {
                continue;
            };
            let now_ms = removal.now_ms.max(record.last_used_at_ms);
            for owner in &removal.owners {
                transaction::remove_owner_in_write(
                    &write,
                    removal.key,
                    removal.exact_bytes,
                    owner,
                    now_ms,
                    lease_now_ms,
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Local mirror-setting prerequisite only; no producer enables mirrors
    /// yet. Caller holds its serialized mirror-set guard and, on downgrade,
    /// has rechecked that no other mirrored room references this ContentId.
    /// The transfer preserves other owners and leases. The normal budget
    /// may then evict eligible ordinary copies, including the downgraded one;
    /// own uploads, mirrors and active leases keep their existing protection.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_scoped_attachment_mirror(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        content_id: hub_core::ids::ContentId,
        expected_revision: u64,
        mirror: bool,
        now_ms: u64,
    ) -> Result<PhysicalBlobRecord, PhysicalBlobStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let lease_now = self.store.content_lease_now_ms();
        transaction::swap_scoped_attachment_mirror_in_write(
            &write,
            key,
            exact_bytes,
            content_id,
            expected_revision,
            mirror,
            now_ms,
            lease_now,
        )?;
        if !mirror {
            super::budget::enforce_in_write(
                &write,
                self.store.storage_budget(),
                now_ms,
                lease_now,
                None,
            )?;
        }
        let record = {
            let table = write.open_table(super::RECORDS)?;
            transaction::read_record(&table, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?
        };
        write.commit()?;
        Ok(record)
    }
    pub fn admit_unowned(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        now: u64,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let result = transaction::admit_unowned_in_write(&write, key, exact_bytes, now)?;
        write.commit()?;
        Ok(result)
    }
    /// A serve lease of a blob this device holds a record of is committed without waiting for
    /// the disk ([`serve_only`]); one that creates the record, as a download or an import
    /// does, waits for it.
    pub fn acquire_lease(
        &self,
        input: PhysicalBlobLeaseInput,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let mut write = self.store.database().begin_write()?;
        let now_ms = input.now_ms;
        // Downloading another account's Space attachment is how a copy reaches the disk.
        let cache = input.kind == PhysicalBlobLeaseKind::Download
            && matches!(input.scope, PhysicalBlobLeaseScope::ScopedAttachment(_));
        let held = {
            let records = write.open_table(super::RECORDS)?;
            transaction::read_record(&records, input.key)?.is_some()
        };
        let kind = input.kind;
        let result =
            transaction::acquire_lease_in_write(&write, input, self.store.content_lease_now_ms())?;
        let after = if result.1 == PhysicalBlobApply::Inserted {
            match self.store.make_room_in_write(
                &write,
                result.0.exact_bytes,
                now_ms,
                Some(result.0.key),
                cache,
            ) {
                Ok(after) => after,
                Err(PhysicalBlobStoreError::StorageFull) => {
                    drop(write);
                    self.store
                        .reclaim_refused_copy(result.0.exact_bytes, now_ms, result.0.key)?;
                    return Err(PhysicalBlobStoreError::StorageFull);
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if held && kind == PhysicalBlobLeaseKind::Serve {
            serve_only(&mut write)?;
        }
        write.commit()?;
        self.store.note_budget_commit(after);
        Ok(result)
    }
    /// A serve lease's release is committed without waiting for the disk ([`serve_only`]).
    pub fn release_lease(
        &self,
        token: PhysicalBlobLeaseToken,
        now: u64,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let mut write = self.store.database().begin_write()?;
        let result = transaction::release_lease_in_write(
            &write,
            token,
            now,
            self.store.content_lease_now_ms(),
        )?;
        if result.0.kind == PhysicalBlobLeaseKind::Serve {
            serve_only(&mut write)?;
        }
        write.commit()?;
        Ok(result)
    }
    /// A serve lease's renewal is committed without waiting for the disk ([`serve_only`]).
    pub fn renew_lease(
        &self,
        token: PhysicalBlobLeaseToken,
        now: u64,
        ttl: u64,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let mut write = self.store.database().begin_write()?;
        let result = transaction::renew_lease_in_write(
            &write,
            token,
            now,
            self.store.content_lease_now_ms(),
            ttl,
        )?;
        if result.0.kind == PhysicalBlobLeaseKind::Serve {
            serve_only(&mut write)?;
        }
        write.commit()?;
        Ok(result)
    }
    pub fn claim(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        record_revision: u64,
        token: PhysicalBlobGcClaimToken,
        expected_tags: Vec<PhysicalBlobTag>,
        now_ms: u64,
    ) -> Result<(PhysicalBlobGcClaim, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let result = transaction::claim_in_write(
            &write,
            PhysicalBlobClaimInput {
                key,
                exact_bytes,
                record_revision,
                token,
                expected_tags,
                now_ms,
            },
            self.store.content_lease_now_ms(),
        )?;
        write.commit()?;
        Ok(result)
    }
    pub fn release_claim(
        &self,
        key: PhysicalBlobKey,
        token: PhysicalBlobGcClaimToken,
    ) -> Result<PhysicalBlobApply, PhysicalBlobStoreError> {
        let write = self.store.database().begin_write()?;
        let result = transaction::release_claim_in_write(&write, key, token)?;
        write.commit()?;
        Ok(result)
    }
}

/// Sets `write`, which only moves serve leases of blobs already recorded and their use times, to
/// commit without waiting for the disk (redb's `Durability::None`): a serve lease guards a blob
/// from collection while this process serves it, never data, so a blob GET costs no fsync. The
/// write rides the next durable commit; until then every later transaction sees it, the
/// collector's included. A crash may lose it, and the open after it drops every lease the
/// previous process held all the same and arms what no owner holds for collection
/// (`gc::recover_process_leases`), so a lost lease row neither blocks a serve nor stays behind.
fn serve_only(write: &mut redb::WriteTransaction) -> Result<(), PhysicalBlobStoreError> {
    write.set_durability(redb::Durability::None)?;
    Ok(())
}
