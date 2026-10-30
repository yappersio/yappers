use super::*;

fn meta(s: &ReportStatement, expires: u64) -> ReportMeta {
    ReportMeta {
        version: WireVersion::new(),
        reporter: s.reporter,
        target_kind: s.target_kind,
        target_account: s.target_account,
        channel_id: s.channel_id,
        message_id: s.message_id,
        reason: s.reason,
        created_at_ms: s.created_at_ms,
        expires_at_ms: expires,
        state: ReportState::Open,
        receipts: BoundedVec::new(vec![]).expect("empty receipts"),
        ext: Default::default(),
    }
}
/// How a report reached this store.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ingress {
    /// Filed on this device: rate-limited, outside the store-wide caps.
    Submitted,
    /// The local account's report from a sibling device, already rate-limited there.
    Own,
    /// Another account's report from its reporter: rate-limited.
    Direct,
    /// Another account's report through a moderator's catch-up.
    Relayed,
}
impl Ingress {
    /// The local account's own reports count only against their Space, so other Spaces'
    /// books cannot stop them.
    fn own(self) -> bool {
        matches!(self, Self::Submitted | Self::Own)
    }
    fn charged(self) -> bool {
        matches!(self, Self::Submitted | Self::Direct)
    }
}
impl Store {
    pub fn admit_private_report(
        &self,
        report: &SignedReport,
        now: u64,
        ingress: Ingress,
    ) -> Result<bool, ReportStoreError> {
        let statement = report.statement.decode()?;
        let attempt = || self.admit_private_report_attempt(report, &statement, now, ingress);
        let result = attempt();
        if !matches!(result, Err(ReportStoreError::Full)) {
            return result;
        }
        let room = statement.room_id;
        let scope = {
            let read = self.database().begin_read()?;
            // The store-wide caps never refuse the local account's own reports.
            let global = !ingress.own()
                && (read.open_table(REPORTS)?.len()? as usize >= MAX_REPORTS
                    || read.open_table(META)?.len()? as usize >= MAX_ENTRIES
                    || (ingress.charged()
                        && read.open_table(RATES)?.len()? as usize >= MAX_RATES
                        && read
                            .open_table(RATES)?
                            .get(key(room, statement.reporter.as_bytes()).as_slice())?
                            .is_none()));
            (!global).then_some(room)
        };
        if self.maintain_private_reports(scope, now, &[], None)? != ReportMaintenance::Unchanged {
            attempt()
        } else {
            result
        }
    }
    fn admit_private_report_attempt(
        &self,
        r: &SignedReport,
        s: &ReportStatement,
        now: u64,
        ingress: Ingress,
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
        let bytes = encode_canonical_body(r)?;
        check_capacity(&write, s, ingress.own())?;
        if ingress.charged() {
            charge_rate(&write, s, now, ingress.own())?;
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
/// Other accounts' reports each get a share of the store and leave room in their Space for the
/// local account's own open reports.
fn check_capacity(
    write: &redb::WriteTransaction,
    s: &ReportStatement,
    own: bool,
) -> Result<(), ReportStoreError> {
    let (mut own_open, mut count, mut room_records) = (0, 0, 0);
    for item in write
        .open_table(META)?
        .range(key(s.room_id, &[0; 32]).as_slice()..=key(s.room_id, &[255; 32]).as_slice())?
    {
        let (_, v) = item?;
        room_records += 1;
        if let Ok(m) = decode_canonical_body::<ReportMeta>(v.value())
            && m.state == ReportState::Open
        {
            count += 1;
            if m.reporter == s.reporter {
                own_open += 1;
            }
        }
    }
    let (open_cap, room_cap) = if own {
        (MAX_REPORTS_PER_ROOM, MAX_ROOM_ENTRIES)
    } else {
        (MAX_RELAYED_OPEN_PER_ROOM, MAX_RELAYED_ROOM_ENTRIES)
    };
    if count >= open_cap
        || own_open >= MAX_OPEN_REPORTS_PER_REPORTER
        || room_records >= room_cap
        || (!own
            && (write.open_table(REPORTS)?.len()? as usize >= MAX_REPORTS
                || write.open_table(META)?.len()? as usize >= MAX_ENTRIES))
    {
        return Err(ReportStoreError::Full);
    }
    Ok(())
}
fn charge_rate(
    write: &redb::WriteTransaction,
    s: &ReportStatement,
    now: u64,
    own: bool,
) -> Result<(), ReportStoreError> {
    let mut rates = write.open_table(RATES)?;
    let rk = key(s.room_id, s.reporter.as_bytes());
    if !own
        && rates.get(rk.as_slice())?.is_none()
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
            version: WireVersion::new(),
            times: BoundedVec::new(times).expect("at most ten admissions"),
            ext: Default::default(),
        })?
        .as_slice(),
    )?;
    Ok(())
}
