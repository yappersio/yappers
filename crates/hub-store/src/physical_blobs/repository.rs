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
use crate::{Store, StoreError};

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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        transaction::get_in_read(&read, key)
    }
    pub fn owners(
        &self,
        key: PhysicalBlobKey,
        limit: usize,
    ) -> Result<Vec<PhysicalBlobOwner>, PhysicalBlobStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        transaction::custody_in_read(&read)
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
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let touched = transaction::touch_in_write(&write, key, now_ms)?;
        write.commit().map_err(StoreError::from)?;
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
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        super::gc::prune_expired_leases_in_write(&write, now, lease_now)?;
        write.commit().map_err(StoreError::from)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        transaction::candidates_in_read(&read, now, lease_now, limit)
    }
    pub fn claims(&self, limit: usize) -> Result<Vec<PhysicalBlobGcClaim>, PhysicalBlobStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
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
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let cache = matches!(owner.kind, PhysicalBlobOwnerKind::ScopedAttachmentCopy(_));
        let result = transaction::add_owner_in_write(&write, key, bytes, owner, now)?;
        if result.1 != PhysicalBlobApply::Duplicate {
            self.store.make_room_in_write(
                &write,
                bytes,
                result.0.last_used_at_ms,
                Some(key),
                cache,
            )?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn remove_owner(
        &self,
        key: PhysicalBlobKey,
        bytes: u64,
        owner: &PhysicalBlobOwner,
        now: u64,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::remove_owner_in_write(
            &write,
            key,
            bytes,
            owner,
            now,
            self.store.content_lease_now_ms(),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(result)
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
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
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
            let table = write.open_table(super::RECORDS).map_err(StoreError::from)?;
            transaction::read_record(&table, key)?.ok_or(PhysicalBlobStoreError::RecordMissing)?
        };
        write.commit().map_err(StoreError::from)?;
        Ok(record)
    }
    pub fn admit_unowned(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        now: u64,
    ) -> Result<(PhysicalBlobRecord, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::admit_unowned_in_write(&write, key, exact_bytes, now)?;
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn acquire_lease(
        &self,
        input: PhysicalBlobLeaseInput,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let now_ms = input.now_ms;
        // Downloading another account's Space attachment is how a copy reaches the disk.
        let cache = input.kind == PhysicalBlobLeaseKind::Download
            && matches!(input.scope, PhysicalBlobLeaseScope::ScopedAttachment(_));
        let result =
            transaction::acquire_lease_in_write(&write, input, self.store.content_lease_now_ms())?;
        if result.1 == PhysicalBlobApply::Inserted {
            self.store.make_room_in_write(
                &write,
                result.0.exact_bytes,
                now_ms,
                Some(result.0.key),
                cache,
            )?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn release_lease(
        &self,
        token: PhysicalBlobLeaseToken,
        now: u64,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::release_lease_in_write(
            &write,
            token,
            now,
            self.store.content_lease_now_ms(),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn renew_lease(
        &self,
        token: PhysicalBlobLeaseToken,
        now: u64,
        ttl: u64,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::renew_lease_in_write(
            &write,
            token,
            now,
            self.store.content_lease_now_ms(),
            ttl,
        )?;
        write.commit().map_err(StoreError::from)?;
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
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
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
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn release_claim(
        &self,
        key: PhysicalBlobKey,
        token: PhysicalBlobGcClaimToken,
    ) -> Result<PhysicalBlobApply, PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::release_claim_in_write(&write, key, token)?;
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
    pub fn complete_claim(
        &self,
        key: PhysicalBlobKey,
        token: PhysicalBlobGcClaimToken,
        now: u64,
    ) -> Result<PhysicalBlobGcClaim, PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::complete_claim_in_write(
            &write,
            key,
            token,
            now,
            self.store.content_lease_now_ms(),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(result)
    }
}
