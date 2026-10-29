use super::*;

impl WriterQueue {
    pub(crate) fn report_frame(&self, frame: RoomScopedFrame, at: u64) -> bool {
        // Decode body metadata once, before taking either lock.
        let authors = match &frame.kind {
            RoomScopedFrameKind::ReportRelay { entries, .. } => entries
                .as_slice()
                .iter()
                .map(|r| {
                    r.decode().and_then(|r| {
                        r.statement
                            .decode()
                            .map(|s| (r.report_id, s.reporter, s.target_account))
                    })
                })
                .collect::<Result<Vec<_>, _>>(),
            RoomScopedFrameKind::ReportExchange { offers, .. } => Ok(offers
                .as_slice()
                .iter()
                .map(|o| (o.id, o.reporter, o.target))
                .collect()),
            _ => Ok(vec![]),
        };
        let Ok(authors) = authors else {
            return false;
        };
        let class = if matches!(frame.kind, RoomScopedFrameKind::ReportReceipt { .. }) {
            FrameClass::Repair
        } else {
            FrameClass::Bulk
        };
        let Ok(queued) = QueuedFrame::new(frame, class) else {
            return false;
        };
        let mut s = self.reports().state();
        if s.unsupported {
            return false;
        }
        let Some(a) = s.access.filter(|a| a.member) else {
            return false;
        };
        if !permits(&queued.frame.kind, a.local_mod, a.peer_mod)
            || !authors
                .iter()
                .all(|(_, r, t)| sharing(a.local, a.local_mod, a.peer, *r, *t))
        {
            return false;
        }
        let body = matches!(queued.frame.kind, RoomScopedFrameKind::ReportRelay { .. });
        if body && authors.iter().any(|(id, _, _)| !s.ready(*id, at)) {
            return true;
        }
        let bytes = queued.encoded_len;
        if s.outbound + bytes > SESSION_BYTES {
            s.rate_limited = true;
            return false;
        }
        let mut state = self.shared().state();
        let accepted = state.admit(queued, false);
        if accepted {
            s.outbound += bytes;
            if body {
                for (id, _, _) in authors {
                    s.peer(id).in_flight = true;
                }
            }
        }
        #[cfg(test)]
        self.shared().pump_for_test(&mut state);
        drop(state);
        self.shared().ready.notify_one();
        accepted
    }
    pub(crate) fn mark_report_unsupported(&self) {
        let mut s = self.reports().state();
        s.unsupported = true;
        self.discard_report_frames();
    }
    pub(crate) fn set_report_access(
        &self,
        local: AccountId,
        peer: AccountId,
        member: bool,
        local_mod: bool,
        peer_mod: bool,
    ) -> bool {
        let mut s = self.reports().state();
        let access = Access {
            local,
            peer,
            member,
            local_mod,
            peer_mod,
        };
        if s.access == Some(access) {
            return false;
        }
        s.access = Some(access);
        // Knowledge is permission-dependent. Rates and refusal backoff are not.
        for (_, v) in s.view.iter_mut() {
            *v = PeerView {
                retry_at: v.retry_at,
                retry_ms: v.retry_ms,
                ..Default::default()
            };
        }
        self.discard_report_frames();
        true
    }
}
