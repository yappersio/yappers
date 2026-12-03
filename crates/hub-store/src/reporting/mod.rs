//! Device-local, private report books. All writes commit durably before receipt.
use crate::{Store, StoreError};

mod admission;
mod maintenance;
pub use admission::Ingress;
use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId},
    reporting::*,
    wire::WireVersion,
};
pub use maintenance::ReportMaintenance;
use maintenance::cleanup;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};

const REPORTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("space_private_reports");
const STATUSES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_private_report_statuses");
const RATES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("space_private_report_rates");
const META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("space_private_report_meta");
type Rows = &'static [u8];
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_OPEN_REPORTS_PER_REPORTER: usize = 16;
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_REPORTS_PER_ROOM: usize = 256;
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_REPORTS: usize = 2048;
pub const REPORT_ROOM_BOOK_BYTES: usize = 32 * 1024 * 1024;
pub const REPORT_BOOK_BYTES: usize = 256 * 1024 * 1024;

/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_ROOM_ENTRIES: usize = 4096;
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_ENTRIES: usize = 16384;
/// One Space's share of the store for reports other accounts filed.
///
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_RELAYED_ROOM_ENTRIES: usize = MAX_ENTRIES / 8;
/// Other accounts' open reports leave a Space room for the local account's own.
///
/// bound: live -- the report book; resolved and expired reports are removed.
pub const MAX_RELAYED_OPEN_PER_ROOM: usize = MAX_REPORTS_PER_ROOM - MAX_OPEN_REPORTS_PER_REPORTER;
/// bound: live -- the report book; resolved and expired reports are removed.
const MAX_ROOM_RATES: usize = 256;
/// bound: live -- the report book; resolved and expired reports are removed.
const MAX_RATES: usize = 4096;
const fn book_bytes(reports: usize, entries: usize, rates: usize) -> usize {
    reports * (SIGNED_REPORT_BYTES + 64)
        + entries * (REPORT_META_BYTES + SIGNED_REPORT_STATUS_BYTES + 128)
        + rates * (REPORT_RATE_ROW_BYTES + 64)
}
const _: () = assert!(book_bytes(MAX_REPORTS, MAX_ENTRIES, MAX_RATES) <= REPORT_BOOK_BYTES);
const _: () = assert!(
    book_bytes(MAX_REPORTS_PER_ROOM, MAX_ROOM_ENTRIES, MAX_ROOM_RATES) <= REPORT_ROOM_BOOK_BYTES
);

#[derive(Debug, thiserror::Error)]
pub enum ReportStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid private report")]
    Invalid,
    #[error("report book full")]
    Full,
    #[error("report rate limited")]
    RateLimited,
}

#[cfg(test)]
mod tests;

store_error_from_redb!(ReportStoreError);
pub(crate) fn initialize(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    write.open_table(REPORTS)?;
    write.open_table(STATUSES)?;
    write.open_table(RATES)?;
    write.open_table(META)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    cleanup(write, None, now, &[], None)?;
    Ok(())
}

fn key(room: RoomId, id: &[u8; 32]) -> Vec<u8> {
    [room.as_bytes().as_slice(), id.as_slice()].concat()
}
impl From<hub_core::codec::CanonicalWireError> for ReportStoreError {
    fn from(_: hub_core::codec::CanonicalWireError) -> Self {
        Self::Invalid
    }
}
fn rate_times(bytes: Option<&[u8]>, now: u64) -> Vec<u64> {
    bytes
        .and_then(|v| decode_canonical_body::<ReportRateRow>(v).ok())
        .map(|r| {
            r.times
                .into_inner()
                .into_iter()
                .filter(|t| now.saturating_sub(*t) < REPORT_RATE_WINDOW_MS)
                .collect()
        })
        .unwrap_or_default()
}
macro_rules! report_reader {
    ($name:ident, $row:ty, $table:ident, $decode:expr) => {
        pub fn $name(&self, room: RoomId, id: ReportId) -> Result<Option<$row>, ReportStoreError> {
            let read = self.database().begin_read()?;
            Ok(read
                .open_table($table)?
                .get(key(room, id.as_bytes()).as_slice())?
                .and_then(|v| ($decode)(v.value()).ok()))
        }
    };
}
impl Store {
    pub fn has_private_reports(&self, room: RoomId) -> Result<bool, ReportStoreError> {
        let read = self.database().begin_read()?;
        Ok(read
            .open_table(META)?
            .range(key(room, &[0; 32]).as_slice()..=key(room, &[255; 32]).as_slice())?
            .next()
            .transpose()?
            .is_some())
    }
    report_reader!(private_report_meta, ReportMeta, META, decode_canonical_body);
    pub fn private_report_metadata_page(
        &self,
        room: RoomId,
        after: Option<ReportId>,
        now: u64,
        limit: usize,
    ) -> Result<Vec<(ReportId, ReportMeta)>, ReportStoreError> {
        let read = self.database().begin_read()?;
        let mut rows = Vec::new();
        for item in read.open_table(META)?.range(
            key(room, after.as_ref().map_or(&[0; 32], |id| id.as_bytes())).as_slice()
                ..=key(room, &[255; 32]).as_slice(),
        )? {
            let (k, v) = item?;
            if k.value().len() == 64
                && let Ok(m) = decode_canonical_body::<ReportMeta>(v.value())
                && m.expires_at_ms >= now
            {
                let id =
                    ReportId::from_bytes(k.value()[32..].try_into().expect("64-byte report key"));
                if after.is_some_and(|a| id <= a) {
                    continue;
                }
                rows.push((id, m));
                if rows.len() == limit.clamp(1, 4096) {
                    break;
                }
            }
        }
        Ok(rows)
    }
    pub fn private_report_rate_available(
        &self,
        room: RoomId,
        reporter: AccountId,
        now: u64,
    ) -> Result<bool, ReportStoreError> {
        let read = self.database().begin_read()?;
        let rate = read
            .open_table(RATES)?
            .get(key(room, reporter.as_bytes()).as_slice())?;
        Ok(rate_times(rate.as_ref().map(|v| v.value()), now).len() < 10)
    }

    report_reader!(private_report, ReportBytes, REPORTS, |b: &[u8]| {
        ReportBytes::from_bytes(b.to_vec())
    });
    report_reader!(
        private_report_status,
        ReportStatusBytes,
        STATUSES,
        |b: &[u8]| ReportStatusBytes::from_bytes(b.to_vec())
    );
    pub fn merge_private_report_status(
        &self,
        status: &SignedReportStatus,
        now: u64,
    ) -> Result<bool, ReportStoreError> {
        let s = status.statement.decode()?;
        let id = key(s.room_id, s.report_id.as_bytes());
        // Settled on one read first: a losing or repeated decision takes no writer.
        let read = self.database().begin_read()?;
        let (meta, held) = (read.open_table(META)?, read.open_table(STATUSES)?);
        if merged(row(&meta, &id)?, row(&held, &id)?, status, &s, now)?.is_none() {
            return Ok(false);
        }
        drop((meta, held, read));
        let write = self.begin_durable_write()?;
        let (mut meta, mut held) = (write.open_table(META)?, write.open_table(STATUSES)?);
        let Some(m) = merged(row(&meta, &id)?, row(&held, &id)?, status, &s, now)? else {
            return Ok(false);
        };
        held.insert(id.as_slice(), encode_canonical_body(status)?.as_slice())?;
        meta.insert(id.as_slice(), encode_canonical_body(&m)?.as_slice())?;
        write.open_table(REPORTS)?.remove(id.as_slice())?;
        drop((meta, held));
        self.commit_durable(write)?;
        Ok(true)
    }
    /// Records `peer`'s receipt of the local `reporter`'s row and, once `delivered`, drops its
    /// body. A repeat receipt still delivers: the threshold can drop after the first.
    pub fn receipt_private_report_by(
        &self,
        room: RoomId,
        id: ReportId,
        reporter: AccountId,
        peer: Option<AccountId>,
        delivered: bool,
    ) -> Result<bool, ReportStoreError> {
        let receipt = |m| receipted(m, reporter, peer, delivered);
        if receipt(self.private_report_meta(room, id)?).is_none() {
            return Ok(false);
        }
        let key = key(room, id.as_bytes());
        let write = self.begin_durable_write()?;
        let Some(m) = receipt(row(&write.open_table(META)?, &key)?) else {
            return Ok(false);
        };
        if m.state == ReportState::Delivered {
            write.open_table(REPORTS)?.remove(key.as_slice())?;
        }
        write
            .open_table(META)?
            .insert(key.as_slice(), encode_canonical_body(&m)?.as_slice())?;
        self.commit_durable(write)?;
        Ok(true)
    }
}
/// The row a winning decision leaves; `None` when the held decision already wins.
fn merged(
    m: Option<ReportMeta>,
    held: Option<SignedReportStatus>,
    status: &SignedReportStatus,
    s: &ReportStatusStatement,
    now: u64,
) -> Result<Option<ReportMeta>, ReportStoreError> {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    let mut m = m.ok_or(ReportStoreError::Invalid)?;
    // A decision cannot predate its report: a lost device could otherwise backdate one.
    if s.created_at_ms > now.saturating_add(skew)
        || s.created_at_ms.saturating_add(skew) < m.created_at_ms
        || m.expires_at_ms < now
    {
        return Err(ReportStoreError::Invalid);
    }
    if let Some(held) = held
        && !status.wins_over(&held)?
    {
        return Ok(None);
    }
    m.state = s.decision.state().ok_or(ReportStoreError::Invalid)?;
    Ok(Some(m))
}
/// The row a receipt leaves; `None` when it changes nothing.
fn receipted(
    m: Option<ReportMeta>,
    reporter: AccountId,
    peer: Option<AccountId>,
    delivered: bool,
) -> Option<ReportMeta> {
    let mut m = m?;
    let mut receipts = m.receipts.as_slice().to_vec();
    let added = peer.filter(|p| !receipts.contains(p) && receipts.len() < 8);
    let deliver = delivered && m.state == ReportState::Open;
    if m.reporter != reporter || (added.is_none() && !deliver) {
        return None;
    }
    receipts.extend(added);
    m.receipts = BoundedVec::new(receipts).expect("at most eight receipts");
    if deliver {
        m.state = ReportState::Delivered;
    }
    Some(m)
}
fn row<T: hub_core::codec::CanonicalBody>(
    table: &impl ReadableTable<Rows, Rows>,
    key: &[u8],
) -> Result<Option<T>, ReportStoreError> {
    table
        .get(key)?
        .map(|v| decode_canonical_body(v.value()).map_err(ReportStoreError::from))
        .transpose()
}
