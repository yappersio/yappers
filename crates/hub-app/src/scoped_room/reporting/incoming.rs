use super::*;

pub(super) struct Incoming<'a> {
    pub(super) uc: ScopedRoomUseCases,
    pub(super) room: RoomId,
    pub(super) peer: AccountId,
    pub(super) queue: &'a WriterQueue,
    pub(super) local: AccountId,
    pub(super) state: Arc<GovernanceState>,
    pub(super) at: u64,
}
impl Incoming<'_> {
    pub(super) fn exchange(
        &self,
        remote: RoomScopeId,
        offers: Vec<ReportOffer>,
        wants: Vec<ReportId>,
    ) -> Result<(), ReportError> {
        if remote != topic(self.room)?
            || (!offers.is_empty() && !is_report_moderator(&self.state, self.local))
            || (!wants.is_empty() && !is_report_moderator(&self.state, self.peer))
        {
            return Err(ReportError::Denied);
        }
        let (receipts, mut statuses) = self.offers(offers)?;
        statuses.extend(self.wants(remote, wants)?);
        self.queue.send_statuses(remote, statuses, self.at);
        self.queue.send_receipts(remote, receipts, false, None);
        Ok(())
    }
    fn offers(
        &self,
        offers: Vec<ReportOffer>,
    ) -> Result<(Vec<ReportId>, Vec<ReportStatusBytes>), ReportError> {
        let mut receipts = Vec::new();
        let mut statuses = Vec::new();
        let peer_mod = is_report_moderator(&self.state, self.peer);
        let shared = |reporter, target| {
            transport::sharing(self.peer, peer_mod, self.local, reporter, target)
        };
        for o in offers {
            if !shared(o.reporter, o.target) {
                continue;
            }
            let held = self.uc.app.store().private_report_meta(self.room, o.id)?;
            let mut need = o.status.is_none();
            if let Some(m) = held {
                if !shared(m.reporter, m.target_account) {
                    continue;
                }
                self.queue.reports().received(o.id);
                let status = self.uc.app.store().private_report_status(self.room, o.id)?;
                let hash = status
                    .as_ref()
                    .map(|r| r.decode().map(|s| report_status_id(s.statement.as_bytes())))
                    .transpose()?;
                need = o.status.is_some_and(|remote| Some(remote) != hash);
                receipts.push(o.id);
                if peer_mod
                    && o.status != hash
                    && let Some(row) = status
                {
                    statuses.push(row);
                }
            }
            self.queue.reports().version(o.id, o.status);
            if need {
                self.queue.reports().request(o.id, o.status);
            }
        }
        Ok((receipts, statuses))
    }
    fn wants(
        &self,
        remote: RoomScopeId,
        wants: Vec<ReportId>,
    ) -> Result<Vec<ReportStatusBytes>, ReportError> {
        let mut statuses = Vec::new();
        for id in wants {
            let Some(m) = self.uc.app.store().private_report_meta(self.room, id)? else {
                continue;
            };
            if !transport::sharing(
                self.local,
                is_report_moderator(&self.state, self.local),
                self.peer,
                m.reporter,
                m.target_account,
            ) {
                continue;
            }
            if !self.queue.reports().has_report(id)
                && let Some(row) = self.uc.app.store().private_report(self.room, id)?
            {
                self.queue.send_report(remote, row, self.at);
            }
            if is_report_moderator(&self.state, self.local)
                && let Some(row) = self.uc.app.store().private_report_status(self.room, id)?
            {
                self.queue.reports().received(id);
                statuses.push(row);
            }
        }
        Ok(statuses)
    }
    pub(super) fn reports(
        &self,
        topic: RoomScopeId,
        entries: Vec<ReportBytes>,
    ) -> Result<(), ReportError> {
        if !is_report_moderator(&self.state, self.local) {
            return Err(ReportError::Denied);
        }
        for entry in entries {
            let id = entry.peek_id()?;
            let mut retry = match self
                .uc
                .receive_report(self.room, self.peer, topic, entry, self.at)
            {
                Ok(id) => {
                    self.queue.reports().received(id);
                    self.queue.reports().accepted(id);
                    None
                }
                Err(error) => Some(match error {
                    ReportError::Store(hub_store::reporting::ReportStoreError::RateLimited) => {
                        transport::RETRY_MAX_MS
                    }
                    _ => transport::RETRY_MIN_MS,
                }),
            };
            if let Some(delay) = retry {
                retry = Some(self.queue.reports().refused(id, self.at, delay));
            }
            self.queue.send_receipts(topic, vec![id], false, retry);
        }
        Ok(())
    }
    pub(super) fn statuses(
        &self,
        topic: RoomScopeId,
        entries: Vec<ReportStatusBytes>,
    ) -> Result<(), ReportError> {
        if !is_report_moderator(&self.state, self.peer) {
            return Err(ReportError::Denied);
        }
        let (mut receipts, mut refused) = (Vec::new(), Vec::new());
        for entry in entries {
            // A decision this build cannot read stays out without costing its page.
            let Ok(status) = entry.decode() else { continue };
            let Ok(st) = status.statement.decode() else {
                continue;
            };
            if self
                .uc
                .app
                .store()
                .private_report_meta(self.room, st.report_id)?
                .is_none_or(|m| {
                    !transport::sharing(self.peer, true, self.local, m.reporter, m.target_account)
                })
            {
                continue;
            }
            let hash = report_status_id(status.statement.as_bytes());
            self.queue.reports().version(st.report_id, Some(hash));
            if self
                .uc
                .receive_report_status(self.room, self.peer, topic, entry, self.at)
                .is_ok()
            {
                self.queue.reports().accepted(st.report_id);
                receipts.push(hash);
            } else {
                self.queue
                    .reports()
                    .refused(st.report_id, self.at, transport::RETRY_MIN_MS);
                refused.push(hash);
            }
        }
        self.queue.send_receipts(topic, receipts, true, None);
        self.queue
            .send_receipts(topic, refused, true, Some(transport::RETRY_MIN_MS));
        Ok(())
    }
    pub(super) fn receipts(
        &self,
        topic: RoomScopeId,
        ids: Vec<ReportId>,
        ext: ReportReceiptExt,
    ) -> Result<(), ReportError> {
        if topic != super::topic(self.room)? || !is_report_moderator(&self.state, self.peer) {
            return Err(ReportError::Denied);
        }
        for id in ids {
            let status = ext.status_receipt.unwrap_or(false);
            let Some(report) = (if status {
                self.queue.reports().pending_status(id)
            } else {
                Some(id)
            }) else {
                continue;
            };
            if let Some(delay) = ext.retry_after_ms {
                self.queue.reports().refused(report, self.at, delay);
            } else if status {
                self.queue.reports().version(report, Some(id));
            } else if self
                .uc
                .receive_report_receipt(self.room, self.peer, topic, report)
                .is_ok()
            {
                self.queue.reports().received(report);
            }
        }
        Ok(())
    }
}
