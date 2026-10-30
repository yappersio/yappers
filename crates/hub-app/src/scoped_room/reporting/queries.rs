use super::*;
use std::cmp::Reverse;

pub const REPORT_PAGE_SIZE: usize = 50;
const REPORT_SCAN_SIZE: usize = 64;

/// A queue position: open reports first, newest first, then id. A page continues after the key
/// itself, so a row that changes state or expires between pages moves no other row past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReportCursor(bool, Reverse<u64>, ReportId);
impl ReportCursor {
    fn of(id: ReportId, m: &ReportMeta) -> Self {
        Self(m.state != ReportState::Open, Reverse(m.created_at_ms), id)
    }
    pub fn to_bytes(self) -> [u8; 41] {
        let mut bytes = [0; 41];
        bytes[0] = u8::from(self.0);
        bytes[1..9].copy_from_slice(&self.1.0.to_be_bytes());
        bytes[9..].copy_from_slice(self.2.as_bytes());
        bytes
    }
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (closed, rest) = bytes
            .split_first()
            .filter(|(c, rest)| **c < 2 && rest.len() == 40)?;
        let (time, id) = rest.split_at(8);
        Some(Self(
            *closed == 1,
            Reverse(u64::from_be_bytes(time.try_into().ok()?)),
            ReportId::from_bytes(id.try_into().ok()?),
        ))
    }
}

impl ScopedRoomUseCases {
    /// Runs `read` for a current report moderator, checked again once it has read.
    fn moderated<T>(
        &self,
        room: RoomId,
        read: impl FnOnce(AccountId) -> Result<T, ReportError>,
    ) -> Result<T, ReportError> {
        let (local, state) = room_context(self, room)?;
        if !is_report_moderator(&state, local) {
            return Err(ReportError::Denied);
        }
        let result = read(local)?;
        if !is_report_moderator(governance::state(&self.app, room)?.as_ref(), local) {
            return Err(ReportError::Denied);
        }
        Ok(result)
    }
    pub fn reports(
        &self,
        room: RoomId,
        after: Option<ReportCursor>,
        now: u64,
    ) -> Result<ScopedReportsPage, ReportError> {
        self.moderated(room, |local| {
            let store = self.app.store();
            let book = store.private_report_metadata_page(room, None, now, MAX_ROOM_ENTRIES)?;
            let mut book: Vec<_> = book
                .into_iter()
                .filter(|(_, m)| m.target_account != Some(local))
                .map(|(id, m)| (ReportCursor::of(id, &m), m))
                .filter(|(at, _)| after.is_none_or(|cursor| *at > cursor))
                .collect();
            book.sort_unstable_by_key(|(at, _)| *at);
            let (mut rows, mut last) = (Vec::new(), None);
            for (at, meta) in book {
                if rows.len() == REPORT_PAGE_SIZE {
                    return Ok(ScopedReportsPage { rows, next: last });
                }
                last = Some(at);
                let statement = if meta.state == ReportState::Open {
                    let Some(row) = store.private_report(room, at.2)? else {
                        continue;
                    };
                    let Ok(statement) = row.decode().and_then(|r| r.statement.decode()) else {
                        continue;
                    };
                    Some(statement)
                } else {
                    None
                };
                rows.push(ScopedReport {
                    report_id: at.2,
                    meta,
                    statement,
                });
            }
            Ok(ScopedReportsPage { rows, next: None })
        })
    }
    pub fn is_report_moderator(&self, room: RoomId) -> Result<bool, ReportError> {
        let (local, state) = room_context(self, room)?;
        Ok(is_report_moderator(&state, local))
    }
    /// Another reporter's report facts in id order: notifications need no queue order.
    pub fn report_facts(
        &self,
        room: RoomId,
        after: Option<ReportId>,
        now: u64,
    ) -> Result<Vec<(ReportId, ReportMeta)>, ReportError> {
        self.moderated(room, |local| {
            let (mut rows, mut cursor) = (Vec::new(), after);
            loop {
                let page = self.app.store().private_report_metadata_page(
                    room,
                    cursor,
                    now,
                    REPORT_SCAN_SIZE,
                )?;
                let complete = page.len() < REPORT_SCAN_SIZE;
                cursor = page.last().map(|(id, _)| *id);
                rows.extend(
                    page.into_iter()
                        .filter(|(_, m)| m.reporter != local && m.target_account != Some(local)),
                );
                if complete || rows.len() > REPORT_PAGE_SIZE {
                    rows.truncate(REPORT_PAGE_SIZE + 1);
                    return Ok(rows);
                }
            }
        })
    }
    pub fn report_delivery(&self, room: RoomId, id: ReportId) -> Result<(bool, bool), ReportError> {
        let (local, state) = room_context(self, room)?;
        let m = self
            .app
            .store()
            .private_report_meta(room, id)?
            .ok_or(ReportError::Denied)?;
        if m.reporter != local {
            return Err(ReportError::Denied);
        }
        let recipients = required(
            &state,
            state.report_moderator_count(),
            local,
            m.target_account,
        ) > 0;
        Ok((
            m.receipts.as_slice().iter().any(|id| *id != local),
            recipients,
        ))
    }
}
