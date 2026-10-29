use super::*;

fn meta(s: &ReportStatement, expires: u64) -> ReportMeta {
    ReportMeta {
        version: 1,
        reporter: s.reporter,
        target_kind: s.target_kind,
        target_account: s.target_account,
        channel_id: s.channel_id,
        message_id: s.message_id,
        reason: s.reason,
        created_at_ms: s.created_at_ms,
        expires_at_ms: expires,
        state: 0,
        receipts: BoundedVec::new(vec![]).expect("empty receipts"),
        ext: Default::default(),
    }
}
impl Store {
    pub fn admit_private_report_from(
        &self,
        report: &SignedReport,
        now: u64,
        direct: bool,
    ) -> Result<bool, ReportStoreError> {
        let statement = report.statement.decode()?;
        let result = self.admit_private_report_attempt(report, &statement, now, direct);
        if !matches!(result, Err(ReportStoreError::Full)) {
            return result;
        }
        let room = statement.room_id;
        let scope = {
            let read = self.database().begin_read()?;
            let global = read.open_table(REPORTS)?.len()? as usize >= MAX_REPORTS
                || read.open_table(META)?.len()? as usize >= MAX_ENTRIES
                || (direct
                    && read.open_table(RATES)?.len()? as usize >= MAX_RATES
                    && read
                        .open_table(RATES)?
                        .get(key(room, statement.reporter.as_bytes()).as_slice())?
                        .is_none());
            (!global).then_some(room)
        };
        if self.maintain_private_reports(scope, now, &[], None)? != ReportMaintenance::Unchanged {
            self.admit_private_report_attempt(report, &statement, now, direct)
        } else {
            result
        }
    }
    fn admit_private_report_attempt(
        &self,
        r: &SignedReport,
        s: &ReportStatement,
        now: u64,
        direct: bool,
    ) -> Result<bool, ReportStoreError> {
        let write = self.begin_durable_write()?;
        let id = key(s.room_id, r.report_id.as_bytes());
        if write.open_table(META)?.get(id.as_slice())?.is_some() {
            return Ok(false);
        }
        if !report_fresh(s.created_at_ms, now) {
            return Err(ReportStoreError::Invalid);
        }
        let expires = s
            .created_at_ms
            .saturating_add(REPORT_TTL_MS)
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        let row = ReportRow {
            version: 1,
            report: ReportBytes::from_value(r)?,
            expires_at_ms: expires,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row)?;
        check_capacity(&write, s)?;
        if direct {
            charge_rate(&write, s, now)?;
        }
        write
            .open_table(REPORTS)?
            .insert(id.as_slice(), bytes.as_slice())?;
        write.open_table(META)?.insert(
            id.as_slice(),
            encode_canonical_body(&meta(s, expires))?.as_slice(),
        )?;
        self.commit_durable(write)?;
        Ok(true)
    }
}
fn check_capacity(
    write: &redb::WriteTransaction,
    s: &ReportStatement,
) -> Result<(), ReportStoreError> {
    let (mut own, mut count, mut room_records) = (0, 0, 0);
    for item in write
        .open_table(META)?
        .range(key(s.room_id, &[0; 32]).as_slice()..=key(s.room_id, &[255; 32]).as_slice())?
    {
        let (_, v) = item?;
        room_records += 1;
        if let Ok(m) = decode_canonical_body::<ReportMeta>(v.value())
            && m.state == 0
        {
            count += 1;
            if m.reporter == s.reporter {
                own += 1;
            }
        }
    }
    if count >= MAX_REPORTS_PER_ROOM
        || own >= MAX_OPEN_REPORTS_PER_REPORTER
        || room_records >= MAX_ROOM_ENTRIES
        || write.open_table(REPORTS)?.len()? as usize >= MAX_REPORTS
        || write.open_table(META)?.len()? as usize >= MAX_ENTRIES
    {
        return Err(ReportStoreError::Full);
    }
    Ok(())
}
fn charge_rate(
    write: &redb::WriteTransaction,
    s: &ReportStatement,
    now: u64,
) -> Result<(), ReportStoreError> {
    let mut rates = write.open_table(RATES)?;
    let rk = key(s.room_id, s.reporter.as_bytes());
    if rates.get(rk.as_slice())?.is_none()
        && (rates.len()? as usize >= MAX_RATES
            || rates
                .range(key(s.room_id, &[0; 32]).as_slice()..=key(s.room_id, &[255; 32]).as_slice())?
                .count()
                >= MAX_ROOM_RATES)
    {
        return Err(ReportStoreError::Full);
    }
    let mut times = rate_times(rates.get(rk.as_slice())?.as_ref().map(|v| v.value()), now);
    if times.len() >= 10 {
        return Err(ReportStoreError::RateLimited);
    }
    times.push(now);
    rates.insert(
        rk.as_slice(),
        encode_canonical_body(&ReportRateRow {
            version: 1,
            times: BoundedVec::new(times).expect("at most ten admissions"),
            ext: Default::default(),
        })?
        .as_slice(),
    )?;
    Ok(())
}
