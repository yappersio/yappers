//! Optional optimization while the startup generation is still exclusively owned.
use redb::ReadableTable;
use std::{path::Path, time::Instant};

use crate::{StoreResult, schema::META};

const WEEK: u64 = 7 * 24 * 60 * 60;
const ATTEMPT: &str = "compaction_attempt_s";
const SUCCESS: &str = "compaction_success_s";
const OUTCOME: &str = "compaction_outcome";
const MAX_BYTES: u64 = 2_000_000_000;

pub(crate) fn is_meta_key(key: &str) -> bool {
    matches!(key, ATTEMPT | SUCCESS | OUTCOME)
}

pub(crate) fn run(
    database: &mut redb::Database,
    path: &Path,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    let now = hub_core::time::unix_now_ms().unwrap_or(0) / 1_000;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    attempt(database, now, bytes, progress)
}

fn attempt(
    database: &mut redb::Database,
    now: u64,
    bytes: u64,
    progress: &dyn Fn(bool),
) -> StoreResult<()> {
    let write = database.begin_write()?;
    let fragmented = write.stats()?.fragmented_bytes();
    let mut meta = write.open_table(META)?;
    let last = meta
        .get(ATTEMPT)?
        .map(|v| v.value())
        .unwrap_or(0)
        .max(meta.get(SUCCESS)?.map(|v| v.value()).unwrap_or(0));
    if now.saturating_sub(last) < WEEK || bytes == 0 {
        return Ok(());
    }
    let skipped = bytes > MAX_BYTES;
    if !skipped && fragmented <= bytes / 4 {
        return Ok(());
    }
    meta.insert(ATTEMPT, now)?;
    meta.insert(OUTCOME, if skipped { 2 } else { 0 })?;
    drop(meta);
    write.commit()?; // An interrupted/failed attempt also waits a week.
    if skipped {
        tracing::info!(bytes, "startup compaction skipped: database exceeds 2 GB");
        return Ok(());
    }
    progress(true);
    let started = Instant::now();
    let result = database.compact();
    progress(false); // compact has no cancel API: never detach or interrupt its writer.
    tracing::info!(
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
    let write = database.begin_write()?;
    {
        let mut meta = write.open_table(META)?;
        meta.insert(SUCCESS, now)?;
        meta.insert(OUTCOME, 1)?;
    }
    write.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
