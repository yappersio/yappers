//! Bounded, restartable expiry work; unexpired replay fences are never displaced.
use crate::transaction::WriteTransaction;
use crate::{ClockSample, Result, Store, StoreCommit, StoreError, data, schema, tables};
use hub_core::mailbox_next::ids::CopyId;

impl Store {
    /// Visits at most 128 expiry entries in one healthy-clock Immediate transaction.
    pub fn sweep_expired(&self, sample: ClockSample) -> Result<StoreCommit<usize>> {
        self.write(sample, true, |tx, now| self.sweep_expired_tx(tx, now))
    }
    pub(crate) fn sweep_expired_tx(&self, tx: &WriteTransaction, now: u64) -> Result<usize> {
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
        for (key, _) in rows {
            let deadline = tables::u64_value(key.get(..8).ok_or(StoreError::Integrity)?)?;
            if deadline >= now {
                cursor = None;
                break;
            }
            let id = CopyId::from_bytes(
                key.get(8..40)
                    .ok_or(StoreError::Integrity)?
                    .try_into()
                    .map_err(|_| StoreError::Integrity)?,
            );
            let tag = *key.get(40).ok_or(StoreError::Integrity)?;
            if key.len() != 41 {
                return Err(StoreError::Integrity);
            }
            cursor = Some(key.clone());
            match tag {
                0 => match data::metadata(tx, id) {
                    Ok(Some(row)) => {
                        if data::fence(row.header.decode()?.not_after)? != deadline {
                            return Err(StoreError::Integrity);
                        }
                        data::terminalize_copy_tx(tx, &row, true)?;
                        removed += 1;
                    }
                    Ok(None) => {
                        tables::remove(tx, schema::EXPIRY, &key)?;
                    }
                    Err(error) if tables::unknown(&error) => {}
                    Err(error) => return Err(error),
                },
                1 => {
                    if let Some(bytes) = tables::raw_get(tx, schema::TOMBSTONES, id.as_bytes())? {
                        if data::fence(tables::u64_value(&bytes)?)? != deadline {
                            return Err(StoreError::Integrity);
                        }
                        tables::remove(tx, schema::TOMBSTONES, id.as_bytes())?;
                        data::release_terminal(tx)?;
                        removed += 1;
                    }
                    tables::remove(tx, schema::EXPIRY, &key)?;
                }
                _ => {}
            }
        }
        if let Some(key) = cursor {
            tables::raw_put(tx, schema::MAINTENANCE, b"expiry", &key)?;
        } else {
            tables::remove(tx, schema::MAINTENANCE, b"expiry")?;
        }
        Ok(removed)
    }
}
