//! Cached exact grant commitments, rebuilt in bounded streaming turns.
//! No digest algorithm changes: streamed bytes match hub-core grant_digest.

use super::usage_key;
use crate::{ClockSample, Result, Store, StoreError, schema, tables};
use hub_core::mailbox_next::{
    grant_digest::{GrantDigestError, grant_digest_hasher},
    ids::{AllocationId, StoreId},
    storage_types::control_rows::{ControlUsage, StoredGrant},
};

pub(crate) const ROWS_PER_TURN: usize = 128;

pub(crate) struct DigestJob {
    allocation: AllocationId,
    generation: u64,
    expected_bytes: u32,
    expected_entries: u32,
    bytes: u32,
    entries: u32,
    cursor: Option<Vec<u8>>,
    hasher: blake3::Hasher,
}

pub(crate) fn framed_length(bytes: &[u8]) -> Result<u32> {
    u32::try_from(bytes.len())
        .map_err(|_| StoreError::Integrity)?
        .checked_add(4)
        .ok_or(StoreError::Integrity)
}

fn error(error: GrantDigestError) -> StoreError {
    match error {
        GrantDigestError::Canonical(error) => StoreError::Canonical(error),
        _ => StoreError::Integrity,
    }
}

pub(crate) fn empty(store: StoreId, allocation: AllocationId) -> Result<[u8; 32]> {
    Ok(*grant_digest_hasher(store, allocation, 0)
        .map_err(error)?
        .finalize()
        .as_bytes())
}

pub(crate) fn start(
    store: StoreId,
    allocation: AllocationId,
    usage: &ControlUsage,
) -> Result<DigestJob> {
    Ok(DigestJob {
        allocation,
        generation: usage.digest_generation,
        expected_bytes: usage.digest_bytes,
        expected_entries: usage
            .active
            .checked_add(usage.retired)
            .ok_or(StoreError::Integrity)?,
        bytes: 0,
        entries: 0,
        cursor: None,
        hasher: grant_digest_hasher(store, allocation, usage.digest_bytes).map_err(error)?,
    })
}

pub(crate) fn step(tx: &impl tables::ReadTables, job: &mut DigestJob) -> Result<Option<[u8; 32]>> {
    let rows = tables::scan_prefix(
        tx,
        schema::GRANT_ORDER,
        job.allocation.as_bytes(),
        job.cursor.as_deref(),
        ROWS_PER_TURN,
        64 * 1024,
    )?;
    for (key, _) in &rows {
        let suffix = key.get(32..).ok_or(StoreError::Integrity)?;
        let row: StoredGrant =
            tables::get(tx, schema::GRANTS, suffix)?.ok_or(StoreError::Integrity)?;
        let (update, _) = row.update.decode_preserving_unknown()?;
        if row.allocation != job.allocation
            || schema::grant_key(update.kind, update.id).as_slice() != suffix
        {
            return Err(StoreError::Integrity);
        }
        let bytes = row.update.as_bytes();
        job.hasher.update(
            &u32::try_from(bytes.len())
                .map_err(|_| StoreError::Integrity)?
                .to_be_bytes(),
        );
        job.hasher.update(bytes);
        job.bytes = job
            .bytes
            .checked_add(framed_length(bytes)?)
            .ok_or(StoreError::Integrity)?;
        job.entries = job.entries.checked_add(1).ok_or(StoreError::Integrity)?;
        job.cursor = Some(key.clone());
    }
    if job.entries > job.expected_entries || job.bytes > job.expected_bytes {
        return Err(StoreError::Integrity);
    }
    if job.entries == job.expected_entries {
        if job.bytes != job.expected_bytes {
            return Err(StoreError::Integrity);
        }
        if !tables::scan_prefix(
            tx,
            schema::GRANT_ORDER,
            job.allocation.as_bytes(),
            job.cursor.as_deref(),
            1,
            1024,
        )?
        .is_empty()
        {
            return Err(StoreError::Integrity);
        }
        return Ok(Some(*job.hasher.finalize().as_bytes()));
    }
    if rows.len() < ROWS_PER_TURN {
        return Err(StoreError::Integrity);
    }
    Ok(None)
}

pub(crate) fn bounded_digest(
    tx: &impl tables::ReadTables,
    store: StoreId,
    allocation: AllocationId,
    usage: &ControlUsage,
) -> Result<Option<[u8; 32]>> {
    step(tx, &mut start(store, allocation, usage)?)
}

impl Store {
    pub(crate) fn abandon_grant_digest(&self, allocation: AllocationId) -> Result<()> {
        let mut active = self
            .grant_digest_job
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        if active
            .as_ref()
            .is_some_and(|job| job.allocation == allocation)
        {
            // Only disposable hash progress is lost. The persistent dirty marker
            // continues to refuse stale digest replies until a rebuild completes.
            *active = None;
        }
        Ok(())
    }

    /// Advances one at-most-128-entry digest rebuild without holding the writer.
    /// True means the exact current digest is available after any required durable
    /// cache commit. False needs another turn for this allocation. One allocation
    /// owns the bounded in-memory hash job until complete; another gets RetryLater.
    /// Restart loses only hash progress, while persisted dirty state refuses stale
    /// Auth/GrantBatch digests until a fresh rebuild finishes.
    pub fn maintain_grant_digest(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<bool> {
        let mut active = self
            .grant_digest_job
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        if active
            .as_ref()
            .is_some_and(|job| job.allocation != allocation)
        {
            return Err(StoreError::RetryLater);
        }
        let result = self.read(|tx| {
            let Some(usage) =
                tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(allocation))?
            else {
                *active = None;
                return Ok(None);
            };
            if usage.digest.is_some() {
                *active = None;
                return Ok(None);
            }
            if active
                .as_ref()
                .is_none_or(|job| job.generation != usage.digest_generation)
            {
                *active = Some(start(self.config.store_id, allocation, &usage)?);
            }
            let job = active.as_mut().ok_or(StoreError::Integrity)?;
            Ok(Some((job.generation, step(tx, job)?)))
        });
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                // A bad allocation must not monopolize the service's bounded job.
                // Its durable dirty marker still prevents reporting a stale digest.
                *active = None;
                return Err(error);
            }
        };
        let Some((generation, digest)) = result else {
            return Ok(true);
        };
        let Some(digest) = digest else {
            return Ok(false);
        };
        let committed = self.write(sample, false, |tx, _| {
            let mut usage: ControlUsage = tables::get(tx, schema::USAGE, &usage_key(allocation))?
                .ok_or(StoreError::Integrity)?;
            if usage.digest_generation != generation {
                return Ok(false);
            }
            usage.digest = Some(digest);
            tables::put(tx, schema::USAGE, &usage_key(allocation), &usage)?;
            Ok(true)
        });
        *active = None;
        committed.map(|value| value.into_outcome())
    }
}
