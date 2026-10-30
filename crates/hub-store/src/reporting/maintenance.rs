use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportMaintenance {
    Unchanged,
    RatesPruned,
    ReportsChanged,
}

/// The report rows and the rate rows reclamation removes.
type Plan = (Vec<Vec<u8>>, Vec<Vec<u8>>);
type Rows = &'static [u8];

/// What startup/maintenance reclamation would change. Only a purge of other reporters' rows or
/// of a banned reporter's rows evicts an unexpired marker; `banned` is ascending.
fn plan(
    meta: &impl ReadableTable<Rows, Rows>,
    rate_rows: &impl ReadableTable<Rows, Rows>,
    room: Option<RoomId>,
    now: u64,
    banned: &[AccountId],
    keep_reporter: Option<AccountId>,
) -> Result<Plan, StoreError> {
    let (first, last) = room.map_or_else(
        || (vec![0; 64], vec![255; 64]),
        |room| (key(room, &[0; 32]), key(room, &[255; 32])),
    );
    let mut changes = Vec::new();
    let mut purged = false;
    for item in meta.range(first.as_slice()..=last.as_slice())? {
        let (k, v) = item?;
        let m = decode_canonical_body::<ReportMeta>(v.value()).ok();
        let remove_reporter = m
            .as_ref()
            .is_some_and(|m| keep_reporter.is_some_and(|local| m.reporter != local));
        purged |= remove_reporter;
        // A banned reporter's rows go whole, so its decided reports cannot hold the book.
        if remove_reporter
            || m.as_ref()
                .is_none_or(|m| m.expires_at_ms < now || banned.binary_search(&m.reporter).is_ok())
        {
            changes.push(k.value().to_vec());
        }
    }
    let mut rates = Vec::new();
    for item in rate_rows.range(first.as_slice()..=last.as_slice())? {
        let (k, v) = item?;
        if purged || rate_times(Some(v.value()), now).is_empty() {
            rates.push(k.value().to_vec());
        }
    }
    Ok((changes, rates))
}
fn outcome((changes, rates): &Plan) -> ReportMaintenance {
    if !changes.is_empty() {
        ReportMaintenance::ReportsChanged
    } else if !rates.is_empty() {
        ReportMaintenance::RatesPruned
    } else {
        ReportMaintenance::Unchanged
    }
}
pub(super) fn cleanup(
    write: &redb::WriteTransaction,
    room: Option<RoomId>,
    now: u64,
    banned: &[AccountId],
    keep_reporter: Option<AccountId>,
) -> Result<ReportMaintenance, StoreError> {
    let rows = plan(
        &write.open_table(META)?,
        &write.open_table(RATES)?,
        room,
        now,
        banned,
        keep_reporter,
    )?;
    let result = outcome(&rows);
    let (changes, rates) = rows;
    for k in rates {
        write.open_table(RATES)?.remove(k.as_slice())?;
    }
    for k in changes {
        for table in [REPORTS, META, STATUSES] {
            write.open_table(table)?.remove(k.as_slice())?;
        }
    }
    Ok(result)
}

impl Store {
    /// Distinguishes reader-visible report changes from internal rate-row housekeeping.
    pub fn maintain_private_reports(
        &self,
        room: Option<RoomId>,
        now: u64,
        banned: &[AccountId],
        keep_reporter: Option<AccountId>,
    ) -> Result<ReportMaintenance, ReportStoreError> {
        let mut last = self
            .report_maintenance
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if banned.is_empty()
            && keep_reporter.is_none()
            && last
                .get(&room)
                .is_some_and(|at| now.saturating_sub(*at) < REPORT_RATE_WINDOW_MS)
        {
            return Ok(ReportMaintenance::Unchanged);
        }
        #[cfg(test)]
        if room.is_some() {
            self.report_room_scans
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            self.report_global_scans
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // An empty pass reads only; the writer re-plans what it changes.
        let read = self.database().begin_read()?;
        let rows = plan(
            &read.open_table(META)?,
            &read.open_table(RATES)?,
            room,
            now,
            banned,
            keep_reporter,
        )?;
        drop(read);
        let mut result = outcome(&rows);
        if result != ReportMaintenance::Unchanged {
            let write = self.begin_durable_write()?;
            result = cleanup(&write, room, now, banned, keep_reporter)?;
            if result != ReportMaintenance::Unchanged {
                self.commit_durable(write)?;
            }
        }
        last.retain(|_, at| now.saturating_sub(*at) < REPORT_RATE_WINDOW_MS);
        last.insert(room, now);
        Ok(result)
    }
}
