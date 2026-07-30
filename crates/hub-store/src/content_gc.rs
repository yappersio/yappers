//! Durable garbage-collection eligibility and exact claims for encrypted content.

use std::collections::BTreeSet;

use hub_core::ids::{CiphertextBlobHash, ContentId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    ContentGcClaim, ContentGcClaimToken, ContentPinRecord, ContentPinStoreError, Store, schema,
};

use crate::pins::persistence::{
    active_lease_count_in_write, arm_eligibility_with_floor, decode_claim, decode_content_key,
    decode_lease, decode_lease_key, decode_pin, has_live_reference, next_revision,
    read_claim_in_write, read_pin_in_write, remove_claim, remove_lease, remove_pin,
    require_monotonic_time, write_claim, write_pin,
};
use crate::pins::remove_physical_content_owner;

pub const MAX_CONTENT_GC_CANDIDATES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentGcCandidate {
    pub content_id: ContentId,
    pub record_revision: u64,
    pub hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub eligible_after_ms: u64,
    pub last_used_at_ms: u64,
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
        let claimed = claimed_content_in_write(&write)?;
        let mut changed = 0_usize;
        for mut record in records {
            if claimed.contains(&record.content_id) {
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

    pub fn candidates(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<ContentGcCandidate>, ContentPinStoreError> {
        if limit > MAX_CONTENT_GC_CANDIDATES {
            return Err(ContentPinStoreError::CandidateLimit);
        }
        let read = self.store.database().begin_read()?;
        let active = active_content_in_read(&read, self.store.content_lease_now_ms())?;
        let claimed = claimed_content_in_read(&read)?;
        let pins = read.open_table(schema::CONTENT_PINS)?;
        let mut candidates = Vec::new();
        for row in pins.iter()? {
            let (key, value) = row?;
            let record = decode_pin(decode_content_key(key.value())?, value.value())?;
            require_monotonic_time(&record, now_ms)?;
            let Some(eligible_after_ms) = record.eligible_after_ms else {
                continue;
            };
            if eligible_after_ms <= now_ms
                && !has_live_reference(&record, now_ms)
                && !active.contains(&record.content_id)
                && !claimed.contains(&record.content_id)
            {
                candidates.push(candidate(&record, eligible_after_ms));
            }
        }
        candidates.sort_by_key(|candidate| (candidate.last_used_at_ms, candidate.content_id));
        candidates.truncate(limit);
        Ok(candidates)
    }

    /// Creates a durable exact-generation claim before external tag/blob deletion.
    ///
    /// Caller must hold exclusive access to the process content-operation barrier.
    pub fn claim(
        &self,
        content_id: ContentId,
        expected_revision: u64,
        token: ContentGcClaimToken,
        now_ms: u64,
    ) -> Result<ContentGcClaim, ContentPinStoreError> {
        if token.as_bytes() == &[0; 16] {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        let write = self.store.database().begin_write()?;
        if let Some(existing) = read_claim_in_write(&write, content_id)? {
            if existing.token == token && existing.record_revision == expected_revision {
                if now_ms < existing.claimed_at_ms {
                    return Err(ContentPinStoreError::TimeRegression);
                }
                write.commit()?;
                return Ok(existing);
            }
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        let record =
            read_pin_in_write(&write, content_id)?.ok_or(ContentPinStoreError::GcNotEligible)?;
        require_eligible(&record, expected_revision, now_ms)?;
        remove_stale_leases_or_reject_active(
            &write,
            content_id,
            self.store.content_lease_now_ms(),
        )?;
        let claim = ContentGcClaim {
            content_id,
            token,
            record_revision: record.revision,
            hash: record.hash,
            ciphertext_bytes: record.ciphertext_bytes,
            claimed_at_ms: now_ms,
        };
        write_claim(&write, &claim)?;
        write.commit()?;
        Ok(claim)
    }

    pub fn get_claim(
        &self,
        content_id: ContentId,
    ) -> Result<Option<ContentGcClaim>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_GC_CLAIMS)?;
        table
            .get(content_id.as_bytes().as_slice())?
            .map(|value| decode_claim(content_id, value.value()))
            .transpose()
    }

    pub fn list_claims(&self) -> Result<Vec<ContentGcClaim>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_GC_CLAIMS)?;
        let mut claims = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let content_id = decode_content_key(key.value())?;
            claims.push(decode_claim(content_id, value.value())?);
        }
        if claims.len() > crate::MAX_CONTENT_PIN_RECORDS_TOTAL {
            return Err(ContentPinStoreError::RecordQuota);
        }
        claims.sort_by_key(|claim| claim.content_id);
        Ok(claims)
    }

    /// Releases a failed external collection attempt for later retry.
    pub fn release_claim(
        &self,
        content_id: ContentId,
        token: ContentGcClaimToken,
    ) -> Result<bool, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let Some(claim) = read_claim_in_write(&write, content_id)? else {
            write.commit()?;
            return Ok(false);
        };
        if claim.token != token {
            return Err(ContentPinStoreError::GcClaimMismatch);
        }
        remove_claim(&write, content_id)?;
        write.commit()?;
        Ok(true)
    }

    /// Removes durable metadata after exact external ciphertext collection succeeds.
    ///
    /// Caller must hold exclusive access to the process content-operation barrier.
    pub fn complete_claim(
        &self,
        content_id: ContentId,
        token: ContentGcClaimToken,
        now_ms: u64,
    ) -> Result<ContentGcClaim, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let claim = read_claim_in_write(&write, content_id)?
            .ok_or(ContentPinStoreError::GcClaimMismatch)?;
        if claim.token != token {
            return Err(ContentPinStoreError::GcClaimMismatch);
        }
        if now_ms < claim.claimed_at_ms {
            return Err(ContentPinStoreError::TimeRegression);
        }
        let record =
            read_pin_in_write(&write, content_id)?.ok_or(ContentPinStoreError::GcClaimMismatch)?;
        if record.revision != claim.record_revision
            || record.hash != claim.hash
            || record.ciphertext_bytes != claim.ciphertext_bytes
        {
            return Err(ContentPinStoreError::GcClaimMismatch);
        }
        require_eligible(&record, claim.record_revision, now_ms)?;
        remove_stale_leases_or_reject_active(
            &write,
            content_id,
            self.store.content_lease_now_ms(),
        )?;
        remove_pin(&write, content_id)?;
        remove_claim(&write, content_id)?;
        write.commit()?;
        Ok(claim)
    }
}

fn candidate(record: &ContentPinRecord, eligible_after_ms: u64) -> ContentGcCandidate {
    ContentGcCandidate {
        content_id: record.content_id,
        record_revision: record.revision,
        hash: record.hash,
        ciphertext_bytes: record.ciphertext_bytes,
        eligible_after_ms,
        last_used_at_ms: record.last_used_at_ms,
    }
}

fn require_eligible(
    record: &ContentPinRecord,
    expected_revision: u64,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    require_monotonic_time(record, now_ms)?;
    if record.revision != expected_revision
        || has_live_reference(record, now_ms)
        || record
            .eligible_after_ms
            .is_none_or(|eligible_after_ms| eligible_after_ms > now_ms)
    {
        return Err(ContentPinStoreError::GcNotEligible);
    }
    Ok(())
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

fn active_content_in_read(
    read: &redb::ReadTransaction,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let table = read.open_table(schema::CONTENT_LEASES)?;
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

fn claimed_content_in_write(
    write: &redb::WriteTransaction,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let table = write.open_table(schema::CONTENT_GC_CLAIMS)?;
    claimed_content_from_table(&table)
}

fn claimed_content_in_read(
    read: &redb::ReadTransaction,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let table = read.open_table(schema::CONTENT_GC_CLAIMS)?;
    claimed_content_from_table(&table)
}

fn claimed_content_from_table(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let mut claimed = BTreeSet::new();
    for row in table.iter()? {
        let (key, value) = row?;
        let content_id = decode_content_key(key.value())?;
        decode_claim(content_id, value.value())?;
        claimed.insert(content_id);
    }
    Ok(claimed)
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
    use crate::{ContentPinOwnerId, ContentPinReason, ContentPinReference};

    fn content(byte: u8) -> ContentId {
        ContentId::from_bytes([byte; 32])
    }

    fn hash(byte: u8) -> CiphertextBlobHash {
        CiphertextBlobHash::from_bytes([byte; 32])
    }

    #[test]
    fn final_reference_grace_claim_and_completion_are_exact() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let pins = store.content_pins();
        let gc = ContentGcRepository::new(&store);
        let reference = ContentPinReference {
            owner_id: ContentPinOwnerId::from_bytes([1; 16]),
            reason: ContentPinReason::User,
            created_at_ms: 10,
            expires_at_ms: None,
            retain_until_ms: 10,
        };
        pins.add_reference(content(1), hash(2), 100, reference.clone(), 10)
            .unwrap();
        let removed = pins
            .remove_reference(content(1), &reference, 20)
            .unwrap()
            .unwrap();
        let eligible = removed.eligible_after_ms.unwrap();
        assert!(gc.candidates(eligible - 1, 1).unwrap().is_empty());
        let candidate = gc.candidates(eligible, 1).unwrap().remove(0);
        let token = ContentGcClaimToken::from_bytes([3; 16]);
        let claim = gc
            .claim(content(1), candidate.record_revision, token, eligible)
            .unwrap();
        assert!(matches!(
            gc.complete_claim(
                content(1),
                ContentGcClaimToken::from_bytes([4; 16]),
                eligible
            ),
            Err(ContentPinStoreError::GcClaimMismatch)
        ));
        gc.complete_claim(content(1), claim.token, eligible)
            .unwrap();
        assert!(pins.get(content(1)).unwrap().is_none());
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
}
