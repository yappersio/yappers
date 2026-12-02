//! Bounded, restartable expiry work; unexpired replay fences are never displaced.
use crate::MaintenanceOutcome;
use crate::quarantine::RowCursor;
use crate::transaction::WriteTransaction;
use crate::{ClockSample, Result, Store, StoreCommit, StoreError, data, schema, tables};
use hub_core::mailbox::ids::{AllocationId, CopyId};

impl Store {
    /// Reclaims at most 128 expiry entries in one healthy-clock Immediate transaction.
    /// One bounded index lookahead identifies remaining due work.
    pub fn sweep_expired(&self, sample: ClockSample) -> Result<StoreCommit<usize>> {
        self.write(sample, true, |tx, now| {
            self.sweep_expired_tx(tx, self.expiry_now(now, sample)?)
        })
    }
    pub(crate) fn sweep_expired_tx(&self, tx: &WriteTransaction, now: u64) -> Result<usize> {
        Ok(self
            .sweep_expired_work_tx(tx, now, &RowCursor::new(None))?
            .processed)
    }
    /// One expiry page; a row it cannot process is quarantined (SRV-07), so
    /// the next turn continues past it instead of failing on it forever.
    pub(crate) fn sweep_expired_work(&self, sample: ClockSample) -> Result<MaintenanceOutcome> {
        Ok(self
            .page_or_quarantine(sample, |at| {
                Ok(self
                    .write(sample, true, |tx, now| {
                        self.sweep_expired_work_tx(tx, self.expiry_now(now, sample)?, at)
                    })?
                    .into_outcome())
            })?
            .unwrap_or(MaintenanceOutcome {
                processed: 1,
                expired_items: 0,
                more_due_work: true,
                quarantined: 1,
                quarantine_stopped: false,
            }))
    }
    fn sweep_expired_work_tx(
        &self,
        tx: &WriteTransaction,
        now: u64,
        at: &RowCursor,
    ) -> Result<MaintenanceOutcome> {
        let after = tables::raw_get(tx, schema::MAINTENANCE, b"expiry")?;
        let rows = tables::scan_prefix(
            tx,
            schema::EXPIRY,
            &[],
            after.as_deref(),
            data::TURN_ROWS,
            data::TURN_BYTES,
        )?;
        let mut cursor = None;
        let mut removed = 0;
        let mut expired_items = 0;
        let mut advanced = false;
        for (key, _) in rows {
            at.set(Some((schema::EXPIRY, key.clone())));
            let deadline = key
                .get(..8)
                .and_then(|bytes| bytes.try_into().ok())
                .map(u64::from_be_bytes)
                .ok_or(StoreError::RowShape)?;
            if deadline >= now {
                cursor = None;
                break;
            }
            let id = CopyId::from_bytes(
                key.get(8..40)
                    .ok_or(StoreError::RowShape)?
                    .try_into()
                    .map_err(|_| StoreError::RowShape)?,
            );
            let tag = *key.get(40).ok_or(StoreError::RowShape)?;
            if key.len() != 41 {
                return Err(StoreError::RowShape);
            }
            cursor = Some(key.clone());
            match tag {
                0 => match data::metadata(tx, id) {
                    Ok(Some(row)) => {
                        // An index row that disagrees with its copy is that
                        // row's own fault.
                        if data::fence(row.header.decode()?.not_after)? != deadline {
                            return Err(StoreError::RowShape);
                        }
                        data::terminalize_copy_tx(tx, &row, true)?;
                        removed += 1;
                        expired_items += 1;
                        advanced = true;
                    }
                    Ok(None) => {
                        tables::remove(tx, schema::EXPIRY, &key)?;
                        advanced = true;
                    }
                    Err(error) if tables::unknown(&error) => {}
                    Err(StoreError::Canonical(_)) => return Err(StoreError::RowShape),
                    Err(error) => return Err(error),
                },
                1 => {
                    if let Some((tombstone_key, not_after)) = data::tombstone(tx, id)? {
                        if data::fence(not_after)? != deadline {
                            return Err(StoreError::RowShape);
                        }
                        let allocation = AllocationId::from_bytes(
                            tombstone_key
                                .get(32..64)
                                .and_then(|bytes| bytes.try_into().ok())
                                .ok_or(StoreError::Integrity)?,
                        );
                        tables::remove(tx, schema::TOMBSTONES, &tombstone_key)?;
                        data::release_terminal(tx, allocation)?;
                        removed += 1;
                    }
                    tables::remove(tx, schema::EXPIRY, &key)?;
                    advanced = true;
                }
                _ => {}
            }
        }
        let more_due_work = if let Some(key) = cursor.as_deref() {
            let next =
                tables::scan_prefix(tx, schema::EXPIRY, &[], Some(key), 1, data::TURN_BYTES)?;
            next.first().is_some_and(|(key, _)| {
                // A malformed lookahead is handled by its own bounded turn;
                // it cannot roll back the preceding valid reclamation page.
                key.get(..8)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(u64::from_be_bytes)
                    .is_none_or(|deadline| deadline < now)
            })
        } else {
            false
        };
        if !more_due_work {
            cursor = None;
        }
        if let Some(key) = cursor {
            tables::raw_put(tx, schema::MAINTENANCE, b"expiry", &key)?;
        } else {
            tables::remove(tx, schema::MAINTENANCE, b"expiry")?;
        }
        Ok(MaintenanceOutcome {
            processed: removed,
            expired_items,
            more_due_work: advanced && more_due_work,
            quarantined: 0,
            quarantine_stopped: false,
        })
    }
}
