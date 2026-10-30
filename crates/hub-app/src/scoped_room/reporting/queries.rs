use super::*;

pub const REPORT_PAGE_SIZE: usize = 50;

impl ScopedRoomUseCases {
    /// Open reports first, newest first; the id breaks ties, so a cursor keeps its place.
    fn read_report_page<T>(
        &self,
        room: RoomId,
        after: Option<ReportId>,
        now: u64,
        mut project: impl FnMut(ReportId, ReportMeta, AccountId) -> Result<Option<T>, ReportError>,
    ) -> Result<Vec<(ReportId, T)>, ReportError> {
        let (local, state) = room_context(self, room)?;
        if !is_report_moderator(&state, local) {
            return Err(ReportError::Denied);
        }
        let mut book = self.app.store().private_report_metadata_page(
            room,
            None,
            now,
            hub_store::reporting::MAX_ROOM_ENTRIES,
        )?;
        book.retain(|(_, m)| m.target_account != Some(local));
        book.sort_unstable_by_key(|(id, m)| {
            (
                m.state != ReportState::Open,
                std::cmp::Reverse(m.created_at_ms),
                *id,
            )
        });
        let start = after
            .and_then(|cursor| book.iter().position(|(id, _)| *id == cursor))
            .map_or(0, |at| at + 1);
        let mut rows = Vec::new();
        for (id, meta) in book.into_iter().skip(start) {
            if let Some(row) = project(id, meta, local)? {
                rows.push((id, row));
            }
            if rows.len() > REPORT_PAGE_SIZE {
                break;
            }
        }
        if !is_report_moderator(governance::state(&self.app, room)?.as_ref(), local) {
            return Err(ReportError::Denied);
        }
        Ok(rows)
    }
    pub fn reports(
        &self,
        room: RoomId,
        after: Option<ReportId>,
        now: u64,
    ) -> Result<ScopedReportsPage, ReportError> {
        let mut rows = self.read_report_page(room, after, now, |id, meta, _| {
            let statement = if meta.state == ReportState::Open {
                let Some(row) = self.app.store().private_report(room, id)? else {
                    return Ok(None);
                };
                let Ok(statement) = row.decode().and_then(|r| r.statement.decode()) else {
                    return Ok(None);
                };
                Some(statement)
            } else {
                None
            };
            Ok(Some(ScopedReport {
                report_id: id,
                meta,
                statement,
            }))
        })?;
        let next = if rows.len() > REPORT_PAGE_SIZE {
            rows.pop();
            rows.last().map(|(id, _)| *id)
        } else {
            None
        };
        Ok(ScopedReportsPage {
            rows: rows.into_iter().map(|(_, row)| row).collect(),
            next,
        })
    }
    pub fn is_report_moderator(&self, room: RoomId) -> Result<bool, ReportError> {
        let (local, state) = room_context(self, room)?;
        Ok(is_report_moderator(&state, local))
    }
    pub fn report_facts(
        &self,
        room: RoomId,
        after: Option<ReportId>,
        now: u64,
    ) -> Result<Vec<(ReportId, ReportMeta)>, ReportError> {
        self.read_report_page(room, after, now, |_, meta, local| {
            Ok((meta.reporter != local).then_some(meta))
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
