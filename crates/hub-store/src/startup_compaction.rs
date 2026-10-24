//! Optional optimization while the startup generation is still exclusively owned: when
//! pages redb no longer uses are at least [`MIN_FREE_PERCENT`]% of the file and at least
//! [`MIN_FREE_BYTES`], compaction gives them back to the disk.
use redb::ReadableTable;
use std::{path::Path, time::Instant};

use crate::{StoreResult, schema::META};

const DAY: u64 = 24 * 60 * 60;
/// The wait after a compaction: at most one a day, however the file grows meanwhile.
const AFTER_SUCCESS: u64 = DAY;
/// The wait after an attempt that failed, was interrupted, was skipped as too large or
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
const MAX_BYTES: u64 = 2_000_000_000;
/// [`OUTCOME`]: an attempt started; it stays if the compaction never finished.
const OUTCOME_STARTED: u64 = 0;
/// [`OUTCOME`]: the last compaction finished.
const OUTCOME_COMPACTED: u64 = 1;
/// [`OUTCOME`]: skipped, the file being over [`MAX_BYTES`].
const OUTCOME_TOO_LARGE: u64 = 2;
/// [`OUTCOME`]: checked, with too little unused space to compact.
const OUTCOME_NOT_WORTH: u64 = 3;

pub(crate) fn is_meta_key(key: &str) -> bool {
    matches!(key, ATTEMPT | SUCCESS | OUTCOME)
}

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

pub(crate) fn run(
    database: &mut redb::Database,
    path: &Path,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    let now = hub_core::time::unix_now_ms().unwrap_or(0) / 1_000;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    attempt(database, now, bytes, MIN_FREE_BYTES, progress)
}

fn attempt(
    database: &mut redb::Database,
    now: u64,
    bytes: u64,
    min_free: u64,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    // A smaller file cannot hold enough unused pages: no walk over every table.
    if bytes < min_free {
        return Ok(());
    }
    let write = crate::durable_write(database)?;
    {
        let meta = write.open_table(META)?;
        // A time more than a day ahead is stale: a clock that was set ahead must not switch
        // compaction off until that date.
        let stored = |time: u64| {
            if time > now.saturating_add(DAY) {
                0
            } else {
                time
            }
        };
        let attempted = stored(meta.get(ATTEMPT)?.map(|v| v.value()).unwrap_or(0));
        let succeeded = stored(meta.get(SUCCESS)?.map(|v| v.value()).unwrap_or(0));
        let wait = if attempted > succeeded {
            AFTER_FAILURE
        } else {
            AFTER_SUCCESS
        };
        if now.saturating_sub(attempted.max(succeeded)) < wait {
            return Ok(());
        }
    }
    // The file length alone rules a file over the cap out: no walk over every table for it.
    let skipped = bytes > MAX_BYTES;
    // The stats walk every table's tree. A file not worth compacting records its check too,
    // so the next start waits like after a failure instead of walking them again.
    let free = if skipped {
        0
    } else {
        free_bytes(bytes, &write.stats()?)
    };
    let worth = !skipped && worth_compacting(bytes, free, min_free);
    {
        let mut meta = write.open_table(META)?;
        meta.insert(ATTEMPT, now)?;
        let outcome = if skipped {
            OUTCOME_TOO_LARGE
        } else if worth {
            OUTCOME_STARTED
        } else {
            OUTCOME_NOT_WORTH
        };
        meta.insert(OUTCOME, outcome)?;
    }
    write.commit()?; // An interrupted/failed attempt also waits a week.
    if skipped {
        tracing::info!(bytes, "startup compaction skipped: database exceeds 2 GB");
        return Ok(());
    }
    if !worth {
        return Ok(());
    }
    progress(true);
    let started = Instant::now();
    let result = database.compact();
    progress(false); // compact has no cancel API: never detach or interrupt its writer.
    tracing::info!(
        bytes,
        free,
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

#[cfg(test)]
mod tests;
