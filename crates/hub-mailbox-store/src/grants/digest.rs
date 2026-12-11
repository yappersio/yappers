//! Cached exact grant commitments, rebuilt in bounded streaming turns.
//! No digest algorithm changes: streamed bytes match hub-core grant_digest.

use super::usage_key;
use crate::{ClockSample, Result, Store, StoreError, schema, tables};
use hub_core::mailbox::{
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
    /// Whether its allocation was established when the job started (MB-12).
    established: bool,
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
        established: false,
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

/// Digest jobs held at once (SRV-10). Each is a hasher and a cursor, about
/// 2 KiB; past this an established allocation's job evicts the largest
/// unestablished one (MB-12), and other allocations wait for a seat in turn
/// (MBX-11).
///
/// bound: live -- digest jobs in flight; an established job evicts the largest unestablished one.
pub(crate) const MAX_DIGEST_JOBS: usize = 256;
/// Allocations waiting for a digest seat, first come first seated (MBX-11). One id each; past
/// this a newcomer is not queued and asks again when the scheduler visits it.
///
/// bound: live -- waiting allocations; each leaves when seated or when its digest is done.
pub(crate) const MAX_DIGEST_WAITING: usize = 65_536;

/// The digest jobs in their seats and the allocations waiting for one (MBX-11): a seat that
/// frees goes to the allocation that waited longest, and a job that restarts while others
/// wait goes to the back of the line, so restarting jobs cannot hold every seat.
#[derive(Default)]
pub(crate) struct DigestJobs {
    jobs: std::collections::BTreeMap<AllocationId, DigestJob>,
    waiting: std::collections::VecDeque<AllocationId>,
    queued: std::collections::BTreeSet<AllocationId>,
}
impl std::ops::Deref for DigestJobs {
    type Target = std::collections::BTreeMap<AllocationId, DigestJob>;
    fn deref(&self) -> &Self::Target {
        &self.jobs
    }
}
impl std::ops::DerefMut for DigestJobs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.jobs
    }
}
impl DigestJobs {
    /// Puts `allocation` at the back of the line unless it is in it already.
    fn enqueue(&mut self, allocation: AllocationId) {
        if !self.queued.contains(&allocation) && self.waiting.len() < MAX_DIGEST_WAITING {
            self.queued.insert(allocation);
            self.waiting.push_back(allocation);
        }
    }

    fn leave_line(&mut self, allocation: AllocationId) {
        if self.queued.remove(&allocation) {
            self.waiting.retain(|waiting| *waiting != allocation);
        }
    }

    /// Whether `allocation`, which has no seat, takes one now. A free seat goes to the
    /// first waiting allocations in turn; an established allocation takes a free seat at
    /// once, or evicts the largest unestablished job, which then waits at the back (MB-12).
    /// Anyone else not seated joins the line.
    fn take_seat(&mut self, allocation: AllocationId, established: bool) -> bool {
        let free = MAX_DIGEST_JOBS.saturating_sub(self.jobs.len());
        if free > 0 {
            let turn = self
                .waiting
                .iter()
                .take(free)
                .any(|waiting| *waiting == allocation);
            if established || turn || self.waiting.is_empty() {
                self.leave_line(allocation);
                return true;
            }
        } else if established {
            let victim = self
                .jobs
                .iter()
                .filter(|(_, job)| !job.established)
                .max_by_key(|(_, job)| job.remaining())
                .map(|(id, _)| *id);
            if let Some(victim) = victim {
                self.jobs.remove(&victim);
                self.enqueue(victim);
                self.leave_line(allocation);
                return true;
            }
        }
        self.enqueue(allocation);
        false
    }
}

impl DigestJob {
    fn remaining(&self) -> u32 {
        self.expected_entries.saturating_sub(self.entries)
    }
}

impl Store {
    /// Unfinished or waiting digest jobs, so the scheduler keeps advancing them.
    pub(crate) fn grant_digests_pending(&self) -> Result<bool> {
        let jobs = self
            .grant_digest_jobs
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        Ok(!jobs.jobs.is_empty() || !jobs.waiting.is_empty())
    }

    /// The allocation to step next: the first waiting one while a seat is free (MBX-11),
    /// else the next unfinished job after `after`, wrapping.
    pub(crate) fn next_grant_digest(
        &self,
        after: Option<AllocationId>,
    ) -> Result<Option<AllocationId>> {
        let jobs = self
            .grant_digest_jobs
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        if jobs.jobs.len() < MAX_DIGEST_JOBS
            && let Some(first) = jobs.waiting.front()
        {
            return Ok(Some(*first));
        }
        let next = after.and_then(|after| {
            jobs.range((std::ops::Bound::Excluded(after), std::ops::Bound::Unbounded))
                .next()
                .map(|(allocation, _)| *allocation)
        });
        Ok(next.or_else(|| jobs.keys().next().copied()))
    }

    /// Advances one at-most-128-entry digest rebuild without holding the writer.
    /// True means the exact current digest is available after any required durable
    /// cache commit. False needs another turn for this allocation.
    ///
    /// SRV-10: every allocation has its own bounded job, and the scheduler
    /// advances them round-robin, one step each, so a huge or constantly
    /// changing grant set delays only its own digest. When all
    /// [`MAX_DIGEST_JOBS`] are taken, an established allocation's job evicts
    /// the largest unestablished one; anyone else waits for a seat in turn
    /// ([`DigestJobs`], MBX-11) and this returns `RetryLater`. Restart loses
    /// only hash progress, while persisted dirty state refuses stale GrantBatch
    /// digests until a fresh rebuild finishes (Auth answers the last finished
    /// one meanwhile).
    pub fn maintain_grant_digest(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<bool> {
        let mut jobs = self
            .grant_digest_jobs
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        let today = self.service_day(sample);
        let result = self.read(|tx| {
            let Some(usage) =
                tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(allocation))?
            else {
                return Ok(None);
            };
            if usage.digest.is_some() {
                return Ok(None);
            }
            if jobs
                .get(&allocation)
                .is_none_or(|job| job.generation != usage.digest_generation)
            {
                let mut job = start(self.config.store_id, allocation, &usage)?;
                job.established = !self.config.is_public()
                    || crate::standing::load(tx, allocation)?
                        .is_some_and(|standing| standing.established(today));
                if jobs.contains_key(&allocation) {
                    // MBX-11: a job that restarts while others wait gives its seat to
                    // the first of them and waits at the back of the line.
                    if !job.established && !jobs.waiting.is_empty() {
                        jobs.remove(&allocation);
                        jobs.enqueue(allocation);
                        return Err(StoreError::RetryLater);
                    }
                } else if !jobs.take_seat(allocation, job.established) {
                    // MB-12 and MBX-11: only an established job evicts (the largest
                    // unestablished one); anyone else waits for a seat in turn.
                    return Err(StoreError::RetryLater);
                }
                jobs.insert(allocation, job);
            }
            let job = jobs.get_mut(&allocation).ok_or(StoreError::Integrity)?;
            Ok(Some((job.generation, step(tx, job)?)))
        });
        let result = match result {
            Ok(Some(result)) => result,
            Ok(None) => {
                jobs.remove(&allocation);
                jobs.leave_line(allocation);
                return Ok(true);
            }
            Err(StoreError::RetryLater) => return Err(StoreError::RetryLater),
            Err(error) => {
                // A bad allocation drops only its own job. Its durable dirty
                // marker still prevents reporting a stale digest.
                jobs.remove(&allocation);
                return Err(error);
            }
        };
        let (generation, Some(digest)) = result else {
            return Ok(false);
        };
        jobs.remove(&allocation);
        drop(jobs);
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
        committed.map(|value| value.into_outcome())
    }
}

#[cfg(test)]
mod eviction_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::test_support::Fixture;

    fn dirty(f: &Fixture) {
        f.store
            .write(f.clock, false, |tx, _| {
                let key = usage_key(f.allocation);
                let mut usage: ControlUsage = tables::get(tx, schema::USAGE, &key)?.unwrap();
                usage.digest = None;
                usage.digest_generation += 1;
                tables::put(tx, schema::USAGE, &key, &usage)
            })
            .unwrap()
            .into_outcome();
    }

    fn fill(f: &Fixture, established: bool) {
        let usage = f
            .store
            .read(|tx| tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(f.allocation)))
            .unwrap()
            .unwrap();
        let mut jobs = f.store.grant_digest_jobs.lock().unwrap();
        jobs.clear();
        for n in 0..MAX_DIGEST_JOBS {
            let mut id = [0xee; 32];
            id[..8].copy_from_slice(&(n as u64).to_be_bytes());
            let allocation = AllocationId::from_bytes(id);
            let mut job = start(f.store.config.store_id, allocation, &usage).unwrap();
            job.established = established;
            jobs.insert(allocation, job);
        }
    }

    /// MB-12: before, any smaller new job evicted the largest one, so 256
    /// small Sybil jobs pushed out the owner's digest and its `Auth` stayed
    /// `RetryLater`. Now only an established allocation's job evicts, and
    /// only unestablished jobs are evicted.
    #[test]
    fn small_sybil_jobs_never_evict_an_established_digest() {
        let f = Fixture::new(1);
        dirty(&f);
        fill(&f, false);
        assert!(
            matches!(
                f.store.maintain_grant_digest(f.clock, f.allocation),
                Err(StoreError::RetryLater)
            ),
            "an unestablished job evicts nobody"
        );
        f.establish();
        dirty(&f);
        assert!(f.store.maintain_grant_digest(f.clock, f.allocation).is_ok());
        fill(&f, true);
        dirty(&f);
        assert!(
            matches!(
                f.store.maintain_grant_digest(f.clock, f.allocation),
                Err(StoreError::RetryLater)
            ),
            "an established job is never evicted"
        );
    }

    fn sybil(n: u64) -> AllocationId {
        let mut id = [0xee; 32];
        id[..8].copy_from_slice(&n.to_be_bytes());
        AllocationId::from_bytes(id)
    }

    /// A usage row for `allocation` whose digest is dirty at `generation`,
    /// with a grant set larger than one turn.
    fn dirty_usage(f: &Fixture, allocation: AllocationId, generation: u64) {
        f.store
            .write(f.clock, false, |tx, _| {
                tables::put(
                    tx,
                    schema::USAGE,
                    &usage_key(allocation),
                    &ControlUsage {
                        active: 200,
                        retired: 0,
                        bytes: 0,
                        digest_bytes: 200 * 100,
                        digest_generation: generation,
                        digest: None,
                        ext: Default::default(),
                    },
                )
            })
            .unwrap()
            .into_outcome();
    }

    /// MBX-11: a job that restarts gives its seat to the allocation that has
    /// waited longest, and a newcomer queues behind it instead of taking the
    /// freed seat, so restarting Sybil jobs cannot hold every seat.
    #[test]
    fn seats_go_first_in_first_out_and_a_restarting_job_goes_to_the_back() {
        let f = Fixture::new(1);
        dirty(&f);
        fill(&f, false);
        let generation = f
            .store
            .read(|tx| tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(f.allocation)))
            .unwrap()
            .unwrap()
            .digest_generation;
        assert!(matches!(
            f.store.maintain_grant_digest(f.clock, f.allocation),
            Err(StoreError::RetryLater)
        ));
        // A Sybil changes a grant: its job restarts and leaves its seat.
        dirty_usage(&f, sybil(0), generation + 1);
        assert!(matches!(
            f.store.maintain_grant_digest(f.clock, sybil(0)),
            Err(StoreError::RetryLater)
        ));
        // The scheduler offers the waiting owner the freed seat ...
        assert_eq!(f.store.next_grant_digest(None).unwrap(), Some(f.allocation));
        // ... and a newcomer queues behind it rather than taking the seat.
        dirty_usage(&f, sybil(10_000), 1);
        assert!(matches!(
            f.store.maintain_grant_digest(f.clock, sybil(10_000)),
            Err(StoreError::RetryLater)
        ));
        assert!(
            f.store
                .maintain_grant_digest(f.clock, f.allocation)
                .unwrap(),
            "the owner that waited first gets the seat and finishes"
        );
    }
}
