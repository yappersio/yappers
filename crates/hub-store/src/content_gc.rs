//! Durable garbage-collection eligibility and exact claims for encrypted content.

use std::collections::BTreeSet;

use hub_core::ids::{CiphertextBlobHash, ContentId};
use redb::ReadableTable;

use crate::{
    ContentPinStoreError, PhysicalBlobApply, PhysicalBlobGcClaim, PhysicalBlobGcClaimToken,
    PhysicalBlobKey, PhysicalBlobTag, Store, schema,
};

use crate::pins::persistence::{
    PIN_DUE_KEY_BYTES, active_lease_count_in_write, arm_eligibility_with_floor,
    content_ids_for_hash_in_write, content_leases, decode_pin_due_key, has_live_reference,
    next_revision, pin_due_key, read_pin_in_write, remove_lease, remove_pin, unexpired_leases,
    use_time, write_pin,
};
use crate::pins::remove_physical_content_owner;

/// The refresh index rows one eligibility refresh transaction visits at most
/// (BE-02): a refresh never holds the writer for more than these pins.
const REFRESH_PAGE_ROWS: usize = 128;

/// The refresh index rows one eligibility refresh visits at most; what is due
/// past them waits for the next refresh.
const REFRESH_PASS_ROWS: usize = 64 * REFRESH_PAGE_ROWS;

#[cfg(test)]
thread_local! {
    /// Write transactions eligibility refreshes ran on this thread (BE-02).
    pub(crate) static REFRESH_TRANSACTIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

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

    /// Prunes expired timed references and arms records nothing holds any
    /// more. It reads only the pins due by `now_ms` through their refresh index
    /// (BE-02) -- never every pin -- in write transactions of at most
    /// [`REFRESH_PAGE_ROWS`] pins, at most [`REFRESH_PASS_ROWS`] per call, so
    /// other writes run between them; what is due past that waits for the next
    /// refresh. Returns how many records it changed.
    ///
    /// Caller must hold exclusive access to the process content-operation barrier.
    pub fn refresh_eligibility(&self, now_ms: u64) -> Result<usize, ContentPinStoreError> {
        let mut changed = 0_usize;
        let mut visited = 0_usize;
        let mut after = None;
        while visited < REFRESH_PASS_ROWS {
            let page = self.refresh_eligibility_page(now_ms, after.as_ref())?;
            changed = changed
                .checked_add(page.changed)
                .ok_or(ContentPinStoreError::RecordQuota)?;
            visited += page.visited;
            match page.last {
                Some(last) if page.visited == REFRESH_PAGE_ROWS => after = Some(last),
                _ => break,
            }
        }
        Ok(changed)
    }

    /// One refresh transaction: the pins due by `now_ms` past `after`, at most
    /// [`REFRESH_PAGE_ROWS`]. A pin it changes leaves the range or moves before
    /// `after`; one a live lease or a collection claim holds stays for a later
    /// refresh.
    fn refresh_eligibility_page(
        &self,
        now_ms: u64,
        after: Option<&[u8; PIN_DUE_KEY_BYTES]>,
    ) -> Result<RefreshPage, ContentPinStoreError> {
        #[cfg(test)]
        REFRESH_TRANSACTIONS.set(REFRESH_TRANSACTIONS.get() + 1);
        let write = self.store.database().begin_write()?;
        let end = pin_due_key(now_ms, ContentId::from_bytes([0xff; 32]));
        let due = {
            let table = write.open_table(schema::CONTENT_PIN_DUE)?;
            let lower = after.map_or(std::ops::Bound::Unbounded, |after| {
                std::ops::Bound::Excluded(after.as_slice())
            });
            let mut due = Vec::new();
            for row in table.range::<&[u8]>((lower, std::ops::Bound::Included(end.as_slice())))? {
                let (key, _) = row?;
                let key: [u8; PIN_DUE_KEY_BYTES] = key
                    .value()
                    .try_into()
                    .map_err(|_| ContentPinStoreError::InvalidRecord)?;
                due.push(key);
                if due.len() == REFRESH_PAGE_ROWS {
                    break;
                }
            }
            due
        };
        let Some(last) = due.last().copied() else {
            return Ok(RefreshPage {
                changed: 0,
                visited: 0,
                last: None,
            });
        };
        let active = active_content_in_write(&write, self.store.content_lease_now_ms())?;
        let mut changed = 0_usize;
        for key in &due {
            // D5: one row that does not decode must not stop every later record's refresh.
            let content_id = match decode_pin_due_key(key) {
                Ok((_, content_id)) => content_id,
                Err(error @ ContentPinStoreError::InvalidRecord) => {
                    tracing::warn!(%error, "content gc: a due row did not decode; it is dropped");
                    write
                        .open_table(schema::CONTENT_PIN_DUE)?
                        .remove(key.as_slice())?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let row = (|| -> Result<bool, ContentPinStoreError> {
                let Some(mut record) = read_pin_in_write(&write, content_id)? else {
                    // A row naming no pin is derived and stale: dropped.
                    write
                        .open_table(schema::CONTENT_PIN_DUE)?
                        .remove(key.as_slice())?;
                    return Ok(false);
                };
                if crate::physical_blobs::transaction::read_claim_in_write(
                    &write,
                    PhysicalBlobKey::from_bytes(*record.hash.as_bytes()),
                )?
                .is_some()
                {
                    return Ok(false);
                }
                // D5: a clock behind a last use the record stamped, once ahead, takes that use
                // as now: the record waits for its own time, the page goes on.
                let now_ms = use_time(&record, now_ms);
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
                    return Ok(true);
                }
                Ok(false)
            })();
            match row {
                Ok(true) => {
                    changed = changed
                        .checked_add(1)
                        .ok_or(ContentPinStoreError::RecordQuota)?;
                }
                Ok(false) => {}
                Err(error @ ContentPinStoreError::InvalidRecord) => {
                    tracing::warn!(
                        ?content_id,
                        %error,
                        "content gc: a pin row did not decode; its due row is dropped"
                    );
                    write
                        .open_table(schema::CONTENT_PIN_DUE)?
                        .remove(key.as_slice())?;
                }
                Err(error) => return Err(error),
            }
        }
        write.commit()?;
        Ok(RefreshPage {
            changed,
            visited: due.len(),
            last: Some(last),
        })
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
        let now_ms = now_ms.max(claim.claimed_at_ms);

        // BE-02: the aliases come from the hash index, not from every pin.
        let hash = CiphertextBlobHash::from_bytes(*key.as_bytes());
        let mut removed_content_ids = Vec::new();
        for content_id in content_ids_for_hash_in_write(&write, hash)? {
            let record = read_pin_in_write(&write, content_id)?
                .ok_or(ContentPinStoreError::InvalidRecord)?;
            if record.hash != hash {
                return Err(ContentPinStoreError::InvalidRecord);
            }
            if record.ciphertext_bytes != claim.exact_bytes {
                return Err(ContentPinStoreError::BindingConflict);
            }
            let now_ms = use_time(&record, now_ms);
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

/// What one refresh transaction did: the records it changed, the refresh
/// index rows it visited, and the last of them.
struct RefreshPage {
    changed: usize,
    visited: usize,
    last: Option<[u8; PIN_DUE_KEY_BYTES]>,
}

fn active_content_in_write(
    write: &redb::WriteTransaction,
    now_ms: u64,
) -> Result<BTreeSet<ContentId>, ContentPinStoreError> {
    let leases = unexpired_leases(
        &write.open_table(schema::CONTENT_LEASES)?,
        &write.open_table(schema::CONTENT_LEASE_EXPIRIES)?,
        now_ms,
    )?;
    Ok(leases.into_iter().map(|lease| lease.content_id).collect())
}

fn remove_stale_leases_or_reject_active(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    if active_lease_count_in_write(write, content_id, now_ms)? != 0 {
        return Err(ContentPinStoreError::GcNotEligible);
    }
    let stale = content_leases(
        &write.open_table(schema::CONTENT_LEASES)?,
        &write.open_table(schema::CONTENT_LEASE_CONTENTS)?,
        content_id,
    )?;
    for lease in stale {
        remove_lease(write, lease.token)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ContentPinOwnerId, ContentPinReason, ContentPinReference, PhysicalBlobGcClaimToken,
        PhysicalBlobTag,
    };
    use hub_core::ids::CiphertextBlobHash;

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
    fn a_corrupt_pin_row_does_not_stop_the_refresh_page() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        for (content_byte, owner_byte) in [(1, 1), (3, 2)] {
            store
                .content_pins()
                .add_reference(
                    content(content_byte),
                    hash(content_byte + 1),
                    100,
                    ContentPinReference {
                        owner_id: ContentPinOwnerId::from_bytes([owner_byte; 16]),
                        reason: ContentPinReason::Reseed,
                        created_at_ms: 10,
                        expires_at_ms: Some(20),
                        retain_until_ms: 30,
                    },
                    10,
                )
                .unwrap();
        }
        {
            let write = store.database().begin_write().unwrap();
            let mut pins = write.open_table(schema::CONTENT_PINS).unwrap();
            let content_id = content(1);
            let key = content_id.as_bytes();
            let mut value = pins.get(key.as_slice()).unwrap().unwrap().value().to_vec();
            *value.last_mut().unwrap() ^= 0xff;
            pins.insert(key.as_slice(), value.as_slice()).unwrap();
            drop(pins);
            write.commit().unwrap();
        }

        let gc = ContentGcRepository::new(&store);
        assert_eq!(gc.refresh_eligibility(20).unwrap(), 1);
        let behind = store.content_pins().get(content(3)).unwrap().unwrap();
        assert!(
            behind.references.is_empty(),
            "the page went on past the corrupt pin row"
        );
        assert_eq!(
            gc.refresh_eligibility(20).unwrap(),
            0,
            "its due row is dropped"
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

    /// A content id or hash numbered `index`, never all zero.
    fn numbered(marker: u8, index: u32) -> [u8; 32] {
        let mut bytes = [marker; 32];
        bytes[..4].copy_from_slice(&index.to_be_bytes());
        bytes
    }

    /// One reference held by `owner` from 10 on, until `expires_at_ms` if any.
    fn reference(owner: u8, expires_at_ms: Option<u64>) -> ContentPinReference {
        ContentPinReference {
            owner_id: ContentPinOwnerId::from_bytes([owner; 16]),
            reason: ContentPinReason::User,
            created_at_ms: 10,
            expires_at_ms,
            retain_until_ms: 10,
        }
    }

    /// Adds `unrelated` contents in one write: a third kept, a third whose
    /// timed reference lasts past `now_ms`, and a third released at
    /// `now_ms - 1`, so still in their grace at `now_ms`.
    fn add_unrelated(store: &Store, unrelated: u32, now_ms: u64) {
        let write = store.database().begin_write().unwrap();
        for index in 0..unrelated {
            let content_id = ContentId::from_bytes(numbered(0xA1, index));
            let held = reference(1, (index % 3 == 1).then_some(now_ms + 1_000_000));
            crate::pins::add_reference_in_write(
                &write,
                content_id,
                CiphertextBlobHash::from_bytes(numbered(0xB2, index)),
                100,
                held.clone(),
                10,
            )
            .unwrap();
            if index % 3 == 2 {
                crate::pins::remove_reference_in_write(
                    &write,
                    content_id,
                    &held,
                    now_ms - 1,
                    store.content_lease_now_ms(),
                )
                .unwrap();
            }
        }
        write.commit().unwrap();
    }

    /// BE-02: collecting one blob -- the eligibility refresh, its selection, its claim and its
    /// completion -- decodes the same pin and physical rows whether the store holds 64 or
    /// 2_048 unrelated contents (kept, timed past now, or released and still in their grace).
    #[test]
    fn collecting_one_blob_reads_rows_independent_of_unrelated_content() {
        let measure = |unrelated: u32| -> (u64, u64) {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(Some(directory.path())).unwrap();
            let target = content(7);
            let key = PhysicalBlobKey::from_bytes(*hash(8).as_bytes());
            let held = reference(9, None);
            store
                .content_pins()
                .add_reference(target, hash(8), 100, held.clone(), 10)
                .unwrap();
            let now_ms = store
                .content_pins()
                .remove_reference(target, &held, 20)
                .unwrap()
                .unwrap()
                .eligible_after_ms
                .unwrap();
            add_unrelated(&store, unrelated, now_ms);

            crate::pins::persistence::ROWS_READ.set(0);
            crate::physical_blobs::PHYSICAL_ROWS_READ.set(0);
            store.content_gc().refresh_eligibility(now_ms).unwrap();
            let candidates = store.physical_blobs().candidates(now_ms, 1).unwrap();
            assert_eq!(
                candidates
                    .iter()
                    .map(|record| record.key)
                    .collect::<Vec<_>>(),
                vec![key]
            );
            let token = PhysicalBlobGcClaimToken::from_bytes([10; 16]);
            store
                .content_gc()
                .claim_physical_blob(
                    key,
                    100,
                    candidates[0].revision,
                    token,
                    vec![PhysicalBlobTag::Content(target)],
                    now_ms,
                )
                .unwrap();
            let completion = store
                .content_gc()
                .complete_physical_claim(key, token, now_ms)
                .unwrap();
            assert_eq!(completion.removed_content_ids, vec![target]);
            (
                crate::pins::persistence::ROWS_READ.get(),
                crate::physical_blobs::PHYSICAL_ROWS_READ.get(),
            )
        };
        let small = measure(64);
        let large = measure(2_048);
        eprintln!(
            "BE-02 rows decoded collecting one blob (pin rows, physical rows): \
             64 unrelated {small:?}, 2048 unrelated {large:?}"
        );
        assert_eq!(large, small, "rows read grow with unrelated content");
    }

    /// BE-02: a refresh writes in transactions of at most `REFRESH_PAGE_ROWS` pins and stops
    /// after `REFRESH_PASS_ROWS`, the next refresh going on from there; and it reads only the
    /// pins due, so one with nothing due reads none.
    #[test]
    fn a_refresh_runs_in_bounded_transactions_and_the_next_one_goes_on() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let due = u32::try_from(REFRESH_PASS_ROWS).unwrap() + 10;
        let write = store.database().begin_write().unwrap();
        for index in 0..due {
            crate::pins::add_reference_in_write(
                &write,
                ContentId::from_bytes(numbered(0xC3, index)),
                CiphertextBlobHash::from_bytes(numbered(0xD4, index)),
                100,
                reference(1, Some(20)),
                10,
            )
            .unwrap();
        }
        write.commit().unwrap();
        add_unrelated(&store, 300, 100);
        let gc = ContentGcRepository::new(&store);

        assert_eq!(gc.refresh_eligibility(19).unwrap(), 0);
        REFRESH_TRANSACTIONS.set(0);
        assert_eq!(gc.refresh_eligibility(20).unwrap(), REFRESH_PASS_ROWS);
        assert_eq!(
            REFRESH_TRANSACTIONS.get(),
            u64::try_from(REFRESH_PASS_ROWS / REFRESH_PAGE_ROWS).unwrap()
        );
        assert_eq!(gc.refresh_eligibility(20).unwrap(), 10);
        assert_eq!(gc.refresh_eligibility(20).unwrap(), 0);
        crate::pins::persistence::ROWS_READ.set(0);
        assert_eq!(gc.refresh_eligibility(21).unwrap(), 0);
        assert_eq!(
            crate::pins::persistence::ROWS_READ.get(),
            0,
            "nothing due, nothing read"
        );
        crate::pins::persistence::audit_derived_rows(&store.database()).unwrap();
        crate::physical_blobs::gc::audit_eligible_rows(&store.database()).unwrap();
    }
}
