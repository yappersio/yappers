//! Restart-safe bounded candidate expiry, authority retirement and page reclamation.
//! Live pointers are never reclaimed; every released reservation updates all totals.

use super::{decode_key, decode_row, pointer, policy};
use crate::quarantine::RowCursor;
use crate::{Result, Store, StoreError, counters, schema, tables, transaction::WriteTransaction};
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalWireError,
    mailbox::{
        ids::AllocationId,
        records::RecordKind,
        storage_types::{
            record_rows::{
                CandidateRecordRow, RecordGcRow, RecordMaintenanceCursor, StoredRecordRow,
                StoredRecordState,
            },
            retirement::RetiredAuthorityRecord,
        },
    },
};

pub(super) struct GcBudget {
    rows: usize,
    bytes: usize,
}
impl GcBudget {
    pub(super) const fn new() -> Self {
        Self {
            rows: 128,
            bytes: 1024 * 1024,
        }
    }
}

impl Store {
    pub(crate) fn maintain_records_tx(&self, tx: &WriteTransaction, now: u64) -> Result<usize> {
        Ok(self
            .maintain_record_work_tx(tx, now, &RowCursor::new(None))?
            .processed)
    }
    pub(crate) fn maintain_record_work_tx(
        &self,
        tx: &WriteTransaction,
        now: u64,
        at: &RowCursor,
    ) -> Result<crate::MaintenanceOutcome> {
        let mut moved = 0;
        let mut abandoned = 0;
        let mut cursor: RecordMaintenanceCursor = tables::get(tx, schema::MAINTENANCE, b"records")?
            .unwrap_or(RecordMaintenanceCursor {
                candidate_after: None,
                retired_after: None,
                gc_after: None,
                ext: Default::default(),
            });
        let candidates = tables::scan_prefix(
            tx,
            schema::RECORD_CANDIDATES,
            b"",
            cursor.candidate_after.as_ref().map(|key| key.as_slice()),
            128,
            128 * 1024,
        )?;
        for (key, bytes) in &candidates {
            at.set(Some((schema::RECORD_CANDIDATES, key.clone())));
            let Some(candidate) = scan_row::<CandidateRecordRow>(bytes)? else {
                continue;
            };
            if now.saturating_sub(candidate.last_progress_ms) >= policy::DAY_MS {
                let (allocation, kind, id) = decode_key(key).map_err(|_| StoreError::RowShape)?;
                self.abandon_candidate(tx, allocation, kind, id)?;
                abandoned += 1;
                moved += 1;
            }
        }
        cursor.candidate_after = scan_cursor(&candidates)?;
        let retired = tables::scan_prefix(
            tx,
            schema::RECORD_RETIRED,
            b"",
            cursor.retired_after.as_ref().map(|key| key.as_slice()),
            128,
            128 * 1024,
        )?;
        for (key, bytes) in &retired {
            at.set(Some((schema::RECORD_RETIRED, key.clone())));
            let Some(row) = scan_row::<RetiredAuthorityRecord>(bytes)? else {
                continue;
            };
            if u64::from(row.retire_after_day) <= now / policy::DAY_MS {
                let (allocation, kind, id) = decode_key(key).map_err(|_| StoreError::RowShape)?;
                self.retire_to_gc(tx, allocation, kind, id)?;
                moved += 1;
            }
        }
        cursor.retired_after = scan_cursor(&retired)?;
        let garbage = tables::scan_prefix(
            tx,
            schema::RECORD_GC,
            b"",
            cursor.gc_after.as_ref().map(|key| key.as_slice()),
            1,
            1024,
        )?;
        let mut more_gc = false;
        let removed = if let Some((key, _)) = garbage.first() {
            at.set(Some((schema::RECORD_GC, key.clone())));
            let removed = self.cleanup_record_prefix(tx, key, &mut GcBudget::new())?;
            if removed > 0 && tables::raw_get(tx, schema::RECORD_GC, key)?.is_some() {
                // Retain the preceding cursor until this prefix's bounded page
                // reclamation finishes; do not walk past its remaining pages.
                more_gc = true;
            } else {
                cursor.gc_after =
                    Some(BoundedBytes::new(key.clone()).map_err(|_| StoreError::Integrity)?);
                let next = tables::scan_prefix(tx, schema::RECORD_GC, b"", Some(key), 1, 1024)?;
                more_gc = removed > 0 && !next.is_empty();
                if next.is_empty() {
                    cursor.gc_after = None;
                }
            }
            removed
        } else {
            cursor.gc_after = None;
            0
        };
        tables::put(tx, schema::MAINTENANCE, b"records", &cursor)?;
        Ok(crate::MaintenanceOutcome {
            // An abandoned candidate releases its pages in this pass instead of
            // through a GC row, so count that direct reclamation as processed.
            // Retired records still count when their GC prefix is reclaimed.
            processed: removed
                .checked_add(abandoned)
                .ok_or(StoreError::Integrity)?,
            expired_items: 0,
            // Newly abandoned/retired records may sort before the GC cursor;
            // one follow-up also reaches those after the scan wraps.
            more_due_work: moved > 0 || more_gc,
            quarantined: 0,
            quarantine_stopped: false,
        })
    }

    pub(super) fn cleanup_record_prefix(
        &self,
        tx: &WriteTransaction,
        prefix: &[u8],
        budget: &mut GcBudget,
    ) -> Result<usize> {
        if budget.rows == 0 || budget.bytes < policy::MAX_PAGE {
            return Ok(0);
        }
        let entries =
            tables::scan_prefix(tx, schema::RECORD_GC, prefix, None, budget.rows, 128 * 1024)?;
        let mut progressed = 0;
        for (key, bytes) in entries {
            if budget.rows == 0 || budget.bytes < policy::MAX_PAGE {
                break;
            }
            let (allocation, kind, id) = decode_key(&key).map_err(|_| StoreError::RowShape)?;
            let live = pointer(tx, allocation, kind)?;
            // Everything below is this GC row's own shape: a GC row for a
            // live, missing or undeletable record is quarantined, never the
            // store blamed.
            if live.current == Some(id) || live.candidate == Some(id) {
                return Err(StoreError::RowShape);
            }
            let stored: StoredRecordRow = match tables::get(tx, schema::RECORD_HEADS, &key) {
                Ok(Some(row)) => row,
                Err(StoreError::Canonical(CanonicalWireError::Unknown(_)))
                | Err(StoreError::Unsupported) => continue,
                Err(StoreError::Canonical(_)) => return Err(StoreError::RowShape),
                Ok(None) => return Err(StoreError::RowShape),
                Err(error) => return Err(error),
            };
            if stored.state != StoredRecordState::DELETING {
                return Err(StoreError::RowShape);
            }
            let head = stored.head.decode()?;
            let Some(mut gc) = scan_row::<RecordGcRow>(&bytes)? else {
                continue;
            };
            if gc.next_page > head.page_count {
                return Err(StoreError::RowShape);
            }
            while gc.next_page < head.page_count
                && budget.rows > 0
                && budget.bytes >= policy::MAX_PAGE
            {
                let page_key = schema::page_key(allocation, kind, &id, gc.next_page);
                let page = tables::remove(tx, schema::RECORD_PAGES, &page_key)?;
                let bytes = page.as_ref().map_or(0, Vec::len);
                let released = policy::PAGE_CHARGE
                    .checked_add(u64::try_from(bytes).map_err(|_| StoreError::Integrity)?)
                    .ok_or(StoreError::Integrity)?;
                gc.remaining_charge = gc
                    .remaining_charge
                    .checked_sub(released)
                    .ok_or(StoreError::Integrity)?;
                release(tx, allocation, kind, released)?;
                gc.next_page += 1;
                budget.rows -= 1;
                budget.bytes = budget
                    .bytes
                    .checked_sub(bytes)
                    .ok_or(StoreError::Integrity)?;
                progressed += 1;
            }
            if gc.next_page == head.page_count {
                release(tx, allocation, kind, gc.remaining_charge)?;
                tables::remove(tx, schema::RECORD_GC, &key)?;
                tables::remove(tx, schema::RECORD_HEADS, &key)?;
                progressed += 1;
            } else {
                tables::put(tx, schema::RECORD_GC, &key, &gc)?;
            }
        }
        Ok(progressed)
    }
}

fn release(
    tx: &WriteTransaction,
    allocation: AllocationId,
    kind: RecordKind,
    bytes: u64,
) -> Result<()> {
    let mut pointer = pointer(tx, allocation, kind)?;
    let mut global = counters::global(tx)?;
    let mut usage = super::usage(tx, allocation)?;
    pointer.charged_bytes = pointer
        .charged_bytes
        .checked_sub(bytes)
        .ok_or(StoreError::Integrity)?;
    global.record_bytes = global
        .record_bytes
        .checked_sub(bytes)
        .ok_or(StoreError::Integrity)?;
    let charged = usage
        .record_bytes
        .checked_sub(bytes)
        .ok_or(StoreError::Integrity)?;
    counters::set_record_bytes(&mut global, &mut usage, charged)?;
    counters::put_global(tx, &global)?;
    counters::put_allocation_usage(tx, allocation, &usage)?;
    tables::put(
        tx,
        schema::RECORD_POINTERS,
        &schema::record_prefix(allocation, kind),
        &pointer,
    )
}

fn scan_cursor(rows: &[(Vec<u8>, Vec<u8>)]) -> Result<Option<BoundedBytes<66>>> {
    if rows.len() < 128 {
        return Ok(None);
    }
    rows.last()
        .map(|(key, _)| BoundedBytes::new(key.clone()).map_err(|_| StoreError::Integrity))
        .transpose()
}

// Future entries grant no deletion rights. Corruption is an integrity failure,
// never evidence of a newer format.
fn scan_row<T: hub_core::codec::CanonicalBody>(bytes: &[u8]) -> Result<Option<T>> {
    match decode_row(bytes) {
        Ok(row) => Ok(Some(row)),
        Err(StoreError::Canonical(CanonicalWireError::Unknown(_)))
        | Err(StoreError::Unsupported) => Ok(None),
        Err(StoreError::Canonical(_)) => Err(StoreError::RowShape),
        Err(error) => Err(error),
    }
}
