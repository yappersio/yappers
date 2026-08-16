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
    pub fn space_attachment_owner_bindings(
        &self,
        limit: usize,
    ) -> Result<Vec<(PhysicalBlobKey, u64, PhysicalBlobOwner)>, PhysicalBlobStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        transaction::space_attachment_owner_bindings_in_read(&read, limit)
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
        input: PhysicalBlobLeaseInput,
    ) -> Result<(PhysicalBlobLease, PhysicalBlobApply), PhysicalBlobStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let result =
            transaction::acquire_lease_in_write(&write, input, self.store.content_lease_now_ms())?;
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

#[cfg(test)]
mod tests {
    use hub_core::ids::{
        CiphertextBlobHash, ContentId, RoomAttachmentDescriptorCommitment, RoomAttachmentId,
        RoomBrandingId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId,
    };

    use super::*;
    use crate::{
        PhysicalBlobOwnerKind, RoomBrandingPreparationId, SpaceAttachmentPreparationId, Store,
    };

    fn key(byte: u8) -> PhysicalBlobKey {
        PhysicalBlobKey::from_bytes([byte; 32])
    }

    #[test]
    fn space_attachment_owner_bindings_are_exact_filtered_and_bounded() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let repository = store.physical_blobs();
        let preparation = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::SpaceAttachmentPreparation {
                attachment_id: RoomAttachmentId::from_bytes([2; 32]),
                descriptor_commitment: RoomAttachmentDescriptorCommitment::from_bytes([3; 32]),
                preparation_id: SpaceAttachmentPreparationId::from_bytes([4; 16]),
            },
        };
        let accepted = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::SpaceAttachmentPin {
                accepted_message_operation_id: RoomOperationId::from_bytes([5; 32]),
                attachment_id: RoomAttachmentId::from_bytes([6; 32]),
                room_id: RoomId::from_bytes([7; 32]),
                channel_id: RoomChannelId::from_bytes([8; 32]),
                message_id: RoomMessageId::from_bytes([9; 32]),
                descriptor_commitment: RoomAttachmentDescriptorCommitment::from_bytes([10; 32]),
                content_id: ContentId::from_bytes([11; 32]),
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([1; 32]),
                ciphertext_bytes: 100,
                promoted_at_ms: 1,
            },
        };
        let branding = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::BrandingPreparation {
                branding_id: RoomBrandingId::from_bytes([12; 32]),
                preparation_id: RoomBrandingPreparationId::from_bytes([13; 16]),
            },
        };

        repository
            .add_owner(key(2), 200, preparation.clone(), 1)
            .unwrap();
        repository
            .add_owner(key(1), 100, accepted.clone(), 1)
            .unwrap();
        repository.add_owner(key(3), 300, branding, 1).unwrap();

        let bindings = repository.space_attachment_owner_bindings(2).unwrap();
        assert_eq!(bindings.len(), 2);
        assert!(bindings.contains(&(key(2), 200, preparation)));
        assert!(bindings.contains(&(key(1), 100, accepted)));
        assert!(matches!(
            repository.space_attachment_owner_bindings(1),
            Err(PhysicalBlobStoreError::OwnerQuota)
        ));
        assert!(matches!(
            repository.space_attachment_owner_bindings(0),
            Err(PhysicalBlobStoreError::InvalidLimit)
        ));
    }
}
