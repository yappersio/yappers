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
        send_statuses(self.queue, remote, statuses);
        send_receipts(self.queue, remote, receipts, false, None);
        Ok(())
    }
    fn offers(
        &self,
        offers: Vec<ReportOffer>,
    ) -> Result<(Vec<ReportId>, Vec<ReportStatusBytes>), ReportError> {
        let mut receipts = Vec::new();
        let mut statuses = Vec::new();
        for o in offers {
            if o.target
                .is_some_and(|target| target == self.local || target == self.peer)
                || (!is_report_moderator(&self.state, self.peer) && o.reporter != self.peer)
            {
                continue;
            }
            let held = self.uc.app.store().private_report_meta(self.room, o.id)?;
            let mut need = o.status.is_none();
            if let Some(m) = held {
                if m.target_account
                    .is_some_and(|target| target == self.local || target == self.peer)
                    || (!is_report_moderator(&self.state, self.peer) && m.reporter != self.peer)
                {
                    continue;
                }
                self.queue.remember_report_receipt(o.id);
                receipts.push(o.id);
                let status = self.uc.app.store().private_report_status(self.room, o.id)?;
                let hash = status
                    .as_ref()
                    .map(|r| {
                        r.status
                            .decode()
                            .map(|s| report_status_id(s.statement.as_bytes()))
                    })
                    .transpose()?;
                need = o.status.is_some_and(|remote| Some(remote) != hash);
                if is_report_moderator(&self.state, self.peer)
                    && o.status != hash
                    && let Some(row) = status
                {
                    statuses.push(row.status);
                }
            }
            if let Some(hash) = o.status {
                self.queue.remember_report_status(o.id, hash);
            }
            if need {
                self.queue.relay_request(o.id, o.status);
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
            if m.target_account == Some(self.peer)
                || (!is_report_moderator(&self.state, self.local) && m.reporter != self.local)
            {
                continue;
            }
            if !self.queue.report_known(id)
                && self.queue.relay_ready(id, self.at)
                && let Some(row) = self.uc.app.store().private_report(self.room, id)?
            {
                send_report(self.queue, remote, row.report);
            }
            if is_report_moderator(&self.state, self.local)
                && let Some(row) = self.uc.app.store().private_report_status(self.room, id)?
            {
                self.queue.remember_report_receipt(id);
                statuses.push(row.status);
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
            let retry = match self
                .uc
                .receive_report(self.room, self.peer, topic, entry, self.at)
            {
                Ok(id) => {
                    self.queue.remember_report_receipt(id);
                    None
                }
                Err(error) => Some(match error {
                    ReportError::Store(hub_store::reporting::ReportStoreError::RateLimited) => {
                        3_600_000
                    }
                    _ => 60_000,
                }),
            };
            if let Some(delay) = retry {
                self.queue
                    .relay_reject(id, self.at.saturating_add(u64::from(delay)));
            }
            send_receipts(self.queue, topic, vec![id], false, retry);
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
            let status = entry.decode()?;
            let st = status.statement.decode()?;
            if self
                .uc
                .app
                .store()
                .private_report_meta(self.room, st.report_id)?
                .is_none_or(|m| m.target_account == Some(self.peer))
            {
                continue;
            }
            let hash = report_status_id(status.statement.as_bytes());
            self.queue.remember_report_status(st.report_id, hash);
            if self
                .uc
                .receive_report_status(self.room, self.peer, topic, entry, self.at)
                .is_ok()
            {
                receipts.push(hash);
            } else {
                self.queue
                    .relay_reject(st.report_id, self.at.saturating_add(60_000));
                refused.push(hash);
            }
        }
        send_receipts(self.queue, topic, receipts, true, None);
        send_receipts(self.queue, topic, refused, true, Some(60_000));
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
            if let Some(delay) = ext.retry_after_ms {
                self.queue
                    .relay_reject(id, self.at.saturating_add(u64::from(delay)));
                continue;
            }
            if ext.status_receipt.unwrap_or(false) {
                if let Some(report) = self.queue.pending_report_status(id) {
                    self.queue.remember_report_status(report, id);
                }
            } else if self
                .uc
                .receive_report_receipt(self.room, self.peer, topic, id)
                .is_ok()
            {
                self.queue.remember_report_receipt(id);
            }
        }
        Ok(())
    }
}
