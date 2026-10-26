//! Explicit allocator measurements for the greater-than-30-percent free-page trigger.

use crate::{Result, Store, StoreError};

/// One database's measured occupancy and conservative compaction trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionPressure {
    /// Physical file bytes, including allocator headers and preallocated space.
    pub physical_bytes: u64,
    /// redb pages currently allocated to data, indexes and allocator bookkeeping.
    pub allocated_pages: u64,
    /// Current allocator page size in bytes.
    pub page_size: u64,
    /// Exact user key/value bytes reported by redb.
    pub stored_bytes: u64,
    /// Exact tree metadata bytes reported by redb.
    pub metadata_bytes: u64,
    /// Conservative free-page count after removing internal fragmentation.
    /// Uncounted allocator headers and deferred pages never inflate this value.
    pub free_pages_lower_bound: u64,
    /// Key/value plus tree metadata occupancy, in basis points of physical size.
    pub occupancy_basis_points: u16,
    /// True only when the measured lower bound exceeds 30% of counted pages.
    pub should_compact: bool,
}

impl Store {
    /// Measures message and ledger pressure, in that order, without committing.
    /// This explicit maintenance call briefly holds the writer for redb statistics.
    pub fn compaction_pressure(&self) -> Result<(CompactionPressure, CompactionPressure)> {
        let _writer = self.lock_writer()?;
        let message = measure(&self.db, std::fs::metadata(&self.message_path)?.len())?;
        let ledger = measure(&self.ledger, std::fs::metadata(&self.ledger_path)?.len())?;
        Ok((message, ledger))
    }
}

fn measure(db: &redb::Database, physical: u64) -> Result<CompactionPressure> {
    let tx = db.begin_write()?;
    let stats = tx.stats()?;
    let pressure = calculate(
        physical,
        stats.allocated_pages(),
        u64::try_from(stats.page_size()).map_err(|_| StoreError::Integrity)?,
        stats.stored_bytes(),
        stats.metadata_bytes(),
        stats.fragmented_bytes(),
    )?;
    tx.abort()?;
    Ok(pressure)
}

fn calculate(
    physical_bytes: u64,
    allocated_pages: u64,
    page_size: u64,
    stored_bytes: u64,
    metadata_bytes: u64,
    fragmented_bytes: u64,
) -> Result<CompactionPressure> {
    if page_size == 0 || physical_bytes == 0 {
        return Err(StoreError::Integrity);
    }
    let occupied = stored_bytes
        .checked_add(metadata_bytes)
        .ok_or(StoreError::Integrity)?;
    let counted = occupied
        .checked_add(fragmented_bytes)
        .ok_or(StoreError::Integrity)?
        / page_size;
    let free_pages_lower_bound = counted
        .saturating_sub(allocated_pages)
        .min((physical_bytes / page_size).saturating_sub(allocated_pages));
    let counted_pages = u128::from(allocated_pages) + u128::from(free_pages_lower_bound);
    let should_compact = u128::from(free_pages_lower_bound) * 100 > counted_pages * 30;
    let occupancy_basis_points =
        u16::try_from((u128::from(occupied) * 10_000 / u128::from(physical_bytes)).min(10_000))
            .map_err(|_| StoreError::Integrity)?;
    Ok(CompactionPressure {
        physical_bytes,
        allocated_pages,
        page_size,
        stored_bytes,
        metadata_bytes,
        free_pages_lower_bound,
        occupancy_basis_points,
        should_compact,
    })
}

#[cfg(test)]
mod tests {
    //! Internal fragmentation cannot masquerade as completely free pages.
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn only_a_strictly_greater_than_thirty_percent_free_lower_bound_triggers() {
        let thirty = calculate(100 * 4096, 70, 4096, 20 * 4096, 4096, 79 * 4096).unwrap();
        assert_eq!(thirty.free_pages_lower_bound, 30);
        assert!(!thirty.should_compact);
        let thirty_one = calculate(100 * 4096, 69, 4096, 20 * 4096, 4096, 79 * 4096).unwrap();
        assert_eq!(thirty_one.free_pages_lower_bound, 31);
        assert!(thirty_one.should_compact);
        let internal = calculate(100 * 4096, 100, 4096, 20 * 4096, 4096, 79 * 4096).unwrap();
        assert_eq!(internal.free_pages_lower_bound, 0);
        assert!(!internal.should_compact);
        assert_eq!(internal.occupancy_basis_points, 2100);
    }
}
