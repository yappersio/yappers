//! Durable garbage-collection eligibility and exact claims for encrypted content.

use std::collections::BTreeSet;

use hub_core::ids::ContentId;
use redb::ReadableTable;

use crate::{
    ContentPinRecord, ContentPinStoreError, PhysicalBlobApply, PhysicalBlobGcClaim,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobTag, Store, schema,
};

use crate::pins::persistence::{
    active_lease_count_in_write, arm_eligibility_with_floor, decode_content_key, decode_lease,
    decode_lease_key, decode_pin, has_live_reference, next_revision, remove_lease, remove_pin,
    require_monotonic_time, write_pin,
};
use crate::pins::remove_physical_content_owner;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobGcCompletion {
    pub claim: PhysicalBlobGcClaim,
    pub removed_content_ids: Vec<ContentId>,
}

pub struct ContentGcRepository<'store> {
    store: &'store Store,
}

impl<'store> ContentGcRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// Arms records whose final timed reference has expired.
    ///
    /// Caller must hold exclusive access to the process content-operation barrier.
    pub fn refresh_eligibility(&self, now_ms: u64) -> Result<usize, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let records = read_all_pins_in_write(&write)?;
        let active = active_content_in_write(&write, self.store.content_lease_now_ms())?;
        let physical_claimed = crate::physical_blobs::transaction::claimed_keys_in_write(&write)?;
        let mut changed = 0_usize;
        for mut record in records {
            if physical_claimed.contains(&PhysicalBlobKey::from_bytes(*record.hash.as_bytes())) {
                continue;
            }
            require_monotonic_time(&record, now_ms)?;
            let mut retain_floor_ms = record.retained_until_ms;
            let before = record.references.len();
            record.references.retain(|reference| {
                let live = reference
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > now_ms);
                if !live {
                    retain_floor_ms = retain_floor_ms.max(reference.retain_until_ms);
                }
                live
            });
            let pruned = record.references.len() != before;
            record.retained_until_ms = retain_floor_ms;
            let no_live_reference = !has_live_reference(&record, now_ms);
            let should_arm = record.eligible_after_ms.is_none()
                && no_live_reference
                && !active.contains(&record.content_id);
            if pruned || should_arm {
                if no_live_reference && !active.contains(&record.content_id) {
                    remove_physical_content_owner(
                        &write,
                        &record,
                        now_ms,
                        self.store.content_lease_now_ms(),
                        pruned,
                    )?;
                }
                record.revision = next_revision(record.revision)?;
                record.last_used_at_ms = now_ms;
                if should_arm {
                    arm_eligibility_with_floor(&mut record, now_ms, retain_floor_ms)?;
                }
                write_pin(&write, &record)?;
                changed = changed
                    .checked_add(1)
                    .ok_or(ContentPinStoreError::RecordQuota)?;
            }
        }
        write.commit()?;
        Ok(changed)
    }

    /// Creates a durable physical claim before external tag/blob deletion.
    pub fn claim_physical_blob(
        &self,
        key: PhysicalBlobKey,
        exact_bytes: u64,
        record_revision: u64,
        token: PhysicalBlobGcClaimToken,
        expected_tags: Vec<PhysicalBlobTag>,
        now_ms: u64,
    ) -> Result<(PhysicalBlobGcClaim, PhysicalBlobApply), ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let result = crate::physical_blobs::transaction::claim_in_write(
            &write,
            crate::PhysicalBlobClaimInput {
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

    /// Atomically retires every empty content alias for a collected raw hash
    /// and completes the exact physical claim.
    ///
    /// Caller must keep the external blob-store GC guard until this returns.
    pub fn complete_physical_claim(
        &self,
        key: PhysicalBlobKey,
        token: PhysicalBlobGcClaimToken,
        now_ms: u64,
    ) -> Result<PhysicalBlobGcCompletion, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let claim = crate::physical_blobs::transaction::read_claim_in_write(&write, key)?
            .ok_or(ContentPinStoreError::GcClaimMismatch)?;
        if claim.token != token {
            return Err(ContentPinStoreError::GcClaimMismatch);
        }
        if now_ms < claim.claimed_at_ms {
            return Err(ContentPinStoreError::TimeRegression);
        }

        let records = read_all_pins_in_write(&write)?;
        let mut removed_content_ids = Vec::new();
        for record in records {
            if record.hash.as_bytes() != key.as_bytes() {
                continue;
            }
            if record.ciphertext_bytes != claim.exact_bytes {
                return Err(ContentPinStoreError::BindingConflict);
            }
            require_monotonic_time(&record, now_ms)?;
            if !record.references.is_empty()
                || has_live_reference(&record, now_ms)
                || record
                    .eligible_after_ms
                    .is_none_or(|eligible_after_ms| eligible_after_ms > now_ms)
            {
                return Err(ContentPinStoreError::GcNotEligible);
            }
            remove_stale_leases_or_reject_active(
                &write,
                record.content_id,
                self.store.content_lease_now_ms(),
            )?;
            remove_pin(&write, record.content_id)?;
            removed_content_ids.push(record.content_id);
        }
        removed_content_ids.sort_unstable();

        let completed = crate::physical_blobs::transaction::complete_claim_in_write(
            &write,
            key,
            token,
            now_ms,
            self.store.content_lease_now_ms(),
        )?;
        debug_assert_eq!(completed, claim);
        write.commit()?;
        Ok(PhysicalBlobGcCompletion {
            claim,
            removed_content_ids,
        })
    }
}

fn read_all_pins_in_write(
    write: &redb::WriteTransaction,
) -> Result<Vec<ContentPinRecord>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_PINS)?;
    let mut records = Vec::new();
    for row in table.iter()? {
        let (key, value) = row?;
        records.push(decode_pin(decode_content_key(key.value())?, value.value())?);
    }
    if records.len() > crate::MAX_CONTENT_PIN_RECORDS_TOTAL {
        return Err(ContentPinStoreError::RecordQuota);
    }
    Ok(records)
}

fn active_content_in_write(
    write: &redb::WriteTransaction,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_LEASES)?;
    active_content_from_table(&table, now_ms)
}

fn active_content_from_table(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let mut active = BTreeSet::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
        if lease.expires_at_ms > now_ms {
            active.insert(lease.content_id);
        }
    }
    Ok(active)
}

fn remove_stale_leases_or_reject_active(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    if active_lease_count_in_write(write, content_id, now_ms)? != 0 {
        return Err(ContentPinStoreError::GcNotEligible);
    }
    let table = write.open_table(schema::CONTENT_LEASES)?;
    let mut stale = Vec::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let token = decode_lease_key(key.value())?;
        let lease = decode_lease(token, value.value())?;
        if lease.content_id == content_id {
            stale.push(token);
        }
    }
    drop(table);
    for token in stale {
        remove_lease(write, token)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ContentPinOwnerId, ContentPinReason, ContentPinReference, PhysicalBlobGcClaimToken,
        PhysicalBlobTag, RoomBrandingPreparationId, RoomBrandingReleaseIntentId,
    };
    use hub_core::ids::CiphertextBlobHash;
    use hub_core::{
        room_metadata::{
            RoomAvatarContentRef, RoomAvatarMediaType, derive_room_branding_blob_hash,
            derive_room_branding_id,
        },
        wire::WireVersion,
    };

    fn content(byte: u8) -> ContentId {
        ContentId::from_bytes([byte; 32])
    }

    fn hash(byte: u8) -> CiphertextBlobHash {
        CiphertextBlobHash::from_bytes([byte; 32])
    }

    #[test]
    fn timed_reference_is_armed_only_after_expiry() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .content_pins()
            .add_reference(
                content(1),
                hash(2),
                100,
                ContentPinReference {
                    owner_id: ContentPinOwnerId::from_bytes([1; 16]),
                    reason: ContentPinReason::Reseed,
                    created_at_ms: 10,
                    expires_at_ms: Some(20),
                    retain_until_ms: 30,
                },
                10,
            )
            .unwrap();
        let gc = ContentGcRepository::new(&store);
        assert_eq!(gc.refresh_eligibility(19).unwrap(), 0);
        assert_eq!(gc.refresh_eligibility(20).unwrap(), 1);
        let record = store.content_pins().get(content(1)).unwrap().unwrap();
        assert!(record.references.is_empty());
        assert_eq!(
            record.eligible_after_ms,
            Some((20 + crate::CONTENT_GC_GRACE_MS).max(30))
        );
    }

    #[test]
    fn physical_completion_retires_all_empty_content_aliases_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let shared_hash = hash(3);
        let mut eligible = 0;
        for (content_id, owner_byte) in [(content(1), 4), (content(2), 5)] {
            let reference = ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([owner_byte; 16]),
                reason: ContentPinReason::User,
                created_at_ms: 10,
                expires_at_ms: None,
                retain_until_ms: 10,
            };
            store
                .content_pins()
                .add_reference(content_id, shared_hash, 100, reference.clone(), 10)
                .unwrap();
            eligible = eligible.max(
                store
                    .content_pins()
                    .remove_reference(content_id, &reference, 20)
                    .unwrap()
                    .unwrap()
                    .eligible_after_ms
                    .unwrap(),
            );
        }

        let key = PhysicalBlobKey::from_bytes(*shared_hash.as_bytes());
        let candidate = store
            .physical_blobs()
            .candidates(eligible, 1)
            .unwrap()
            .remove(0);
        let token = PhysicalBlobGcClaimToken::from_bytes([6; 16]);
        let (claim, _) = store
            .content_gc()
            .claim_physical_blob(
                key,
                100,
                candidate.revision,
                token,
                vec![PhysicalBlobTag::Content(content(1))],
                eligible,
            )
            .unwrap();
        let revisions = [
            store
                .content_pins()
                .get(content(1))
                .unwrap()
                .unwrap()
                .revision,
            store
                .content_pins()
                .get(content(2))
                .unwrap()
                .unwrap()
                .revision,
        ];
        assert_eq!(
            store
                .content_gc()
                .refresh_eligibility(eligible + 1)
                .unwrap(),
            0
        );
        assert_eq!(
            revisions,
            [
                store
                    .content_pins()
                    .get(content(1))
                    .unwrap()
                    .unwrap()
                    .revision,
                store
                    .content_pins()
                    .get(content(2))
                    .unwrap()
                    .unwrap()
                    .revision,
            ]
        );
        assert!(matches!(
            store.content_gc().complete_physical_claim(
                key,
                PhysicalBlobGcClaimToken::from_bytes([7; 16]),
                eligible,
            ),
            Err(ContentPinStoreError::GcClaimMismatch)
        ));
        assert!(store.content_pins().get(content(1)).unwrap().is_some());
        assert!(store.content_pins().get(content(2)).unwrap().is_some());

        let completion = store
            .content_gc()
            .complete_physical_claim(key, token, eligible)
            .unwrap();
        assert_eq!(completion.claim, claim);
        assert_eq!(completion.removed_content_ids, vec![content(1), content(2)]);
        assert!(store.content_pins().get(content(1)).unwrap().is_none());
        assert!(store.content_pins().get(content(2)).unwrap().is_none());
        assert!(store.physical_blobs().get(key).unwrap().is_none());
        assert!(store.physical_blobs().claims(1).unwrap().is_empty());
    }

    #[test]
    fn physical_completion_preserves_release_pending_branding_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let encoded = b"shared physical avatar bytes";
        let binding: crate::RoomBrandingBinding = RoomAvatarContentRef {
            version: WireVersion::new(),
            branding_id: derive_room_branding_id(encoded),
            blob_hash: derive_room_branding_blob_hash(encoded),
            encoded_bytes: encoded.len() as u32,
            media_type: RoomAvatarMediaType::PNG,
            pixel_width: 2,
            pixel_height: 3,
        }
        .into();
        let content_id = content(8);
        let ciphertext_hash = CiphertextBlobHash::from_bytes(*binding.blob_hash.as_bytes());
        let reference = ContentPinReference {
            owner_id: ContentPinOwnerId::from_bytes([9; 16]),
            reason: ContentPinReason::User,
            created_at_ms: 10,
            expires_at_ms: None,
            retain_until_ms: 10,
        };
        store
            .content_pins()
            .add_reference(
                content_id,
                ciphertext_hash,
                u64::from(binding.encoded_bytes),
                reference.clone(),
                10,
            )
            .unwrap();
        let preparation_id = RoomBrandingPreparationId::from_bytes([10; 16]);
        let (prepared, _) = store
            .room_branding()
            .prepare(None, preparation_id, binding.clone(), 10)
            .unwrap();
        store
            .content_pins()
            .remove_reference(content_id, &reference, 20)
            .unwrap();
        let intent_id = RoomBrandingReleaseIntentId::from_bytes([11; 16]);
        store
            .room_branding()
            .schedule_preparation_release(
                binding.branding_id,
                prepared.revision,
                preparation_id,
                intent_id,
                20,
            )
            .unwrap();

        let key = PhysicalBlobKey::from_bytes(*binding.blob_hash.as_bytes());
        let eligible = store
            .physical_blobs()
            .get(key)
            .unwrap()
            .unwrap()
            .eligible_after_ms
            .unwrap();
        let candidate = store
            .physical_blobs()
            .candidates(eligible, 1)
            .unwrap()
            .remove(0);
        let token = PhysicalBlobGcClaimToken::from_bytes([12; 16]);
        store
            .physical_blobs()
            .claim(
                key,
                u64::from(binding.encoded_bytes),
                candidate.revision,
                token,
                vec![
                    PhysicalBlobTag::Branding(binding.branding_id),
                    PhysicalBlobTag::Content(content_id),
                ],
                eligible,
            )
            .unwrap();

        let completion = store
            .content_gc()
            .complete_physical_claim(key, token, eligible)
            .unwrap();
        assert_eq!(completion.removed_content_ids, vec![content_id]);
        assert!(
            store
                .room_branding()
                .get(binding.branding_id)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store.room_branding().pending_releases(1).unwrap()[0]
                .1
                .intent_id,
            intent_id
        );
        assert!(store.physical_blobs().get(key).unwrap().is_none());
    }
}
