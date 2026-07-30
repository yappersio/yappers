use redb::ReadableDatabase;

use super::{
    model::{
        MAX_PHYSICAL_BLOB_GC_CANDIDATES, PhysicalBlobApply, PhysicalBlobGcClaim,
        PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseKind,
        PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobRecord,
        PhysicalBlobStoreError, PhysicalBlobTag,
    },
    transaction,
};
use crate::{Store, StoreError};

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
    pub fn leases(
        &self,
        key: PhysicalBlobKey,
        limit: usize,
    ) -> Result<Vec<PhysicalBlobLease>, PhysicalBlobStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        transaction::leases_in_read(&read, key, self.store.content_lease_now_ms(), limit)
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
        let result = transaction::add_owner_in_write(&write, key, bytes, owner, now)?;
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
        key: PhysicalBlobKey,
        bytes: u64,
        token: PhysicalBlobLeaseToken,
        scope: PhysicalBlobLeaseScope,
        kind: PhysicalBlobLeaseKind,
        now: u64,
        ttl: u64,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::acquire_lease_in_write(
            &write,
            key,
            bytes,
            token,
            scope,
            kind,
            now,
            self.store.content_lease_now_ms(),
            ttl,
        )?;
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
        bytes: u64,
        revision: u64,
        token: PhysicalBlobGcClaimToken,
        expected_tags: Vec<PhysicalBlobTag>,
        now: u64,
    ) -> Result<(PhysicalBlobGcClaim, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result = transaction::claim_in_write(
            &write,
            key,
            bytes,
            revision,
            token,
            expected_tags,
            now,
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
