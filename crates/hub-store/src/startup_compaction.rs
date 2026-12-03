//! Optional optimization while the startup generation is still exclusively owned: when
//! pages redb no longer uses are at least [`MIN_FREE_PERCENT`]% of the file and at least
//! [`MIN_FREE_BYTES`], compaction gives them back to the disk.
//!
//! The unused-space measure walks every table tree, and redb exposes no cheaper way to
//! count allocated pages at the pinned version. The weekly check therefore runs on the
//! start path ([`check_at_start`]), before any writer of the application exists, and only
//! asks for the next start to compact; the open path itself reads the request and nothing
//! else.
use redb::ReadableDatabase;
use std::{path::Path, time::Instant};

use crate::{StoreResult, schema::META};

const DAY: u64 = 24 * 60 * 60;
/// The wait after a compaction: at most one a day, however the file grows meanwhile.
const AFTER_SUCCESS: u64 = DAY;
/// The wait after a check that failed, was interrupted, was skipped as too large or
/// found too little unused space.
const AFTER_FAILURE: u64 = 7 * DAY;
/// Compaction runs only when unused pages are at least this share of the file... Below
/// 4 GiB redb grows a file by doubling it, so the first growth after a compaction leaves it
/// about half unused; the share is above that, so the doubling slack alone never compacts.
const MIN_FREE_PERCENT: u64 = 60;
/// ...and at least this many bytes: below it the disk it frees is not worth the wait.
const MIN_FREE_BYTES: u64 = 50 * 1024 * 1024;
const ATTEMPT: &str = "compaction_attempt_s";
const SUCCESS: &str = "compaction_success_s";
const OUTCOME: &str = "compaction_outcome";
/// An automatic compaction is never started on a file larger than this, because it cannot be
/// cancelled; a compaction the user asked for has no size limit.
///
/// bound: object -- the size of one item; nothing accumulates.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const AUTO_MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// A phone's file cannot reach the desktop cap without filling its storage first.
///
/// bound: object -- the size of one item; nothing accumulates.
#[cfg(any(target_os = "android", target_os = "ios"))]
const AUTO_MAX_BYTES: u64 = 2_000_000_000;
/// The user asked for a compaction at the next start (value 1).
const REQUESTED: &str = "compaction_requested";
/// [`OUTCOME`]: an attempt started; it stays if the compaction never finished.
const OUTCOME_STARTED: u64 = 0;
/// [`OUTCOME`]: the last compaction finished.
const OUTCOME_COMPACTED: u64 = 1;
/// [`OUTCOME`]: skipped, the file being over [`AUTO_MAX_BYTES`].
const OUTCOME_TOO_LARGE: u64 = 2;
/// [`OUTCOME`]: checked, with too little unused space to compact.
const OUTCOME_NOT_WORTH: u64 = 3;

/// The bytes of a `file_bytes` long database file that no allocated page holds: what
/// compaction can give back.
pub(crate) fn free_bytes(file_bytes: u64, stats: &redb::DatabaseStats) -> u64 {
    let page = u64::try_from(stats.page_size()).unwrap_or(u64::MAX);
    file_bytes.saturating_sub(stats.allocated_pages().saturating_mul(page))
}

/// Whether `free` unused bytes of a `bytes` long file are worth a compaction.
fn worth_compacting(bytes: u64, free: u64, min_free: u64) -> bool {
    free >= min_free && u128::from(free) * 100 >= u128::from(bytes) * u128::from(MIN_FREE_PERCENT)
}

/// Runs the compaction the user asked for. The open path reads the request and stops
/// otherwise; the weekly automatic check runs on the background audit thread.
pub(crate) fn run(
    database: &mut redb::Database,
    path: &Path,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    let requested = {
        let read = database.begin_read()?;
        read.open_table(META)?.get(REQUESTED)?.is_some()
    };
    if !requested {
        return Ok(());
    }
    let now = hub_core::time::unix_now_ms().unwrap_or(0) / 1_000;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    compact_requested(database, now, bytes, progress)
}

/// The weekly automatic check, on the start path. The measure holds redb's single writer for
/// a whole-tree walk, so it runs before the application's writers exist; it only asks the next
/// start to compact, because compaction cannot run beside a live database.
pub(crate) fn check_at_start(database: &redb::Database, path: &Path) -> StoreResult<()> {
    let now = hub_core::time::unix_now_ms().unwrap_or(0) / 1_000;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    check(database, now, bytes, MIN_FREE_BYTES)
}

fn check(database: &redb::Database, now: u64, bytes: u64, min_free: u64) -> StoreResult<()> {
    // A smaller file cannot hold enough unused pages: no walk over every table.
    if bytes < min_free {
        return Ok(());
    }
    let (requested, attempted, succeeded) = {
        let read = database.begin_read()?;
        let meta = read.open_table(META)?;
        (
            meta.get(REQUESTED)?.is_some(),
            meta.get(ATTEMPT)?.map(|v| v.value()).unwrap_or(0),
            meta.get(SUCCESS)?.map(|v| v.value()).unwrap_or(0),
        )
    };
    // A requested pass owns the next start; this check only measures for a later one.
    if requested {
        return Ok(());
    }
    // A time more than a day ahead is stale: a clock that was set ahead must not switch
    // compaction off until that date.
    let stored = |time: u64| {
        if time > now.saturating_add(DAY) {
            0
        } else {
            time
        }
    };
    let attempted = stored(attempted);
    let succeeded = stored(succeeded);
    let wait = if attempted > succeeded {
        AFTER_FAILURE
    } else {
        AFTER_SUCCESS
    };
    if now.saturating_sub(attempted.max(succeeded)) < wait {
        return Ok(());
    }
    // The file length alone rules a file over the cap out: no walk over every table for it.
    let skipped = bytes > AUTO_MAX_BYTES;
    // The stats walk reads every table's tree. A file not worth compacting records its
    // check too, so the next start waits like after a failure instead of walking them
    // again.
    let write = crate::durable_write(database)?;
    let free = if skipped {
        0
    } else {
        free_bytes(bytes, &write.stats()?)
    };
    let worth = !skipped && worth_compacting(bytes, free, min_free);
    {
        let mut meta = write.open_table(META)?;
        meta.insert(ATTEMPT, now)?;
        if worth {
            meta.insert(REQUESTED, 1)?;
        } else if skipped {
            meta.insert(OUTCOME, OUTCOME_TOO_LARGE)?;
        } else {
            meta.insert(OUTCOME, OUTCOME_NOT_WORTH)?;
        }
    }
    write.commit()?;
    if skipped {
        tracing::info!(
            bytes,
            "startup compaction skipped: database exceeds the automatic cap"
        );
    }
    Ok(())
}

fn compact_requested(
    database: &mut redb::Database,
    now: u64,
    bytes: u64,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    let write = crate::durable_write(database)?;
    {
        let mut meta = write.open_table(META)?;
        meta.insert(ATTEMPT, now)?;
        meta.remove(REQUESTED)?;
        meta.insert(OUTCOME, OUTCOME_STARTED)?;
    }
    write.commit()?; // An interrupted/failed attempt also waits a week.
    progress(true);
    let started = Instant::now();
    let result = database.compact();
    progress(false); // compact has no cancel API: never detach or interrupt its writer.
    tracing::info!(
        bytes,
        elapsed_ms = started.elapsed().as_millis(),
        success = result.is_ok(),
        "startup compaction finished"
    );
    if let Err(error) = &result {
        tracing::warn!(%error, "startup compaction failed; ordinary reopen follows");
        return Err(crate::StoreError::Corrupt(
            "optional startup compaction failed",
        ));
    }
    let write = crate::durable_write(database)?;
    {
        let mut meta = write.open_table(META)?;
        meta.insert(SUCCESS, now)?;
        meta.insert(OUTCOME, OUTCOME_COMPACTED)?;
    }
    write.commit()?;
    Ok(())
}

/// What the last startup compaction did, for Settings > Storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionOutcome {
    Started,
    Compacted,
    TooLarge,
    NotWorth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionStatus {
    pub file_bytes: u64,
    pub requested: bool,
    pub last_success_s: Option<u64>,
    pub last_outcome: Option<CompactionOutcome>,
}

impl crate::Store {
    /// Asks for a compaction at the next start: the launch path is the only one that can run
    /// it, without a live transaction or a second user of the database.
    pub fn request_compaction(&self) -> StoreResult<()> {
        let write = crate::durable_write(&self.database())?;
        write.open_table(META)?.insert(REQUESTED, 1)?;
        write.commit()?;
        Ok(())
    }

    pub fn compaction_status(&self) -> StoreResult<CompactionStatus> {
        let read = self.database().begin_read()?;
        let (requested, last_success_s, last_outcome) = {
            let meta = read.open_table(META)?;
            let requested = meta.get(REQUESTED)?.is_some();
            let last_success_s = meta.get(SUCCESS)?.map(|value| value.value());
            let last_outcome = meta
                .get(OUTCOME)?
                .map(|value| value.value())
                .and_then(|outcome| match outcome {
                    OUTCOME_STARTED => Some(CompactionOutcome::Started),
                    OUTCOME_COMPACTED => Some(CompactionOutcome::Compacted),
                    OUTCOME_TOO_LARGE => Some(CompactionOutcome::TooLarge),
                    OUTCOME_NOT_WORTH => Some(CompactionOutcome::NotWorth),
                    _ => None,
                });
            (requested, last_success_s, last_outcome)
        };
        let file_bytes = std::fs::metadata(self.database_path())
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        Ok(CompactionStatus {
            file_bytes,
            requested,
            last_success_s,
            last_outcome,
        })
    }
}

#[cfg(test)]
mod tests;
