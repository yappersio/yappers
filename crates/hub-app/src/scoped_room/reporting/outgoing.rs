use super::*;

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}
fn exchange_frame(
    topic: RoomScopeId,
    offers: &[ReportOffer],
    want: &[ReportId],
) -> RoomScopedFrame {
    frame(RoomScopedFrameKind::ReportExchange {
        topic,
        offers: BoundedVec::new(offers.to_vec()).expect("offer page"),
        want: BoundedVec::new(want.to_vec()).expect("want page"),
        ext: Default::default(),
    })
}

impl WriterQueue {
    /// The session's privacy gate and byte budget, under its report guard `s`; the writer queue
    /// is taken inside it.
    fn admit_report(
        &self,
        s: &mut PeerState,
        frame: RoomScopedFrame,
        authors: &[(AccountId, Option<AccountId>)],
    ) -> bool {
        let Some(a) = s.access.filter(|a| a.member && !s.unsupported) else {
            return false;
        };
        if !permits(&frame.kind, a.local_mod, a.peer_mod)
            || !authors
                .iter()
                .all(|(r, t)| sharing(a.local, a.local_mod, a.peer, *r, *t))
        {
            return false;
        }
        let Ok(bytes) = postcard::experimental::serialized_size(&frame) else {
            return false;
        };
        if s.outbound + bytes > SESSION_BYTES {
            return false;
        }
        let admitted = if matches!(frame.kind, RoomScopedFrameKind::ReportReceipt { .. }) {
            self.enqueue_required(frame)
        } else {
            self.enqueue_bulk(frame)
        };
        let admitted = admitted.unwrap_or(false);
        if admitted {
            s.outbound += bytes;
        }
        admitted
    }
    pub(in crate::scoped_room::reporting) fn send_report(
        &self,
        topic: RoomScopeId,
        report: ReportBytes,
        at: u64,
    ) -> bool {
        let Ok((id, author)) = report.decode().and_then(|r| {
            let s = r.statement.decode()?;
            Ok((r.report_id, (s.reporter, s.target_account)))
        }) else {
            return false;
        };
        let body = frame(RoomScopedFrameKind::ReportRelay {
            topic,
            entries: BoundedVec::new(vec![report]).expect("one report"),
            ext: Default::default(),
        });
        let mut s = self.reports().state();
        let sent = s.view.get(&id).is_some_and(|v| v.in_flight) || self.holds(&body);
        if !sent && !self.admit_report(&mut s, body, &[author]) {
            return false;
        }
        let v = s.peer(id);
        v.in_flight = true;
        v.arm(at);
        true
    }
    pub(in crate::scoped_room::reporting) fn send_statuses(
        &self,
        topic: RoomScopeId,
        statuses: Vec<ReportStatusBytes>,
        at: u64,
    ) {
        let rows: Vec<_> = {
            let s = self.reports().state();
            statuses
                .into_iter()
                .filter_map(|row| {
                    let signed = row.decode().ok()?;
                    let id = signed.statement.decode().ok()?.report_id;
                    let hash = report_status_id(signed.statement.as_bytes());
                    let fresh = s.view.get(&id).is_some_and(|v| {
                        v.received && !v.holds(Some(hash)) && v.pending_status != Some(hash)
                    });
                    fresh.then_some((id, hash, row))
                })
                .collect()
        };
        for page in rows.chunks(REPORT_WANTS) {
            let entries = page.iter().map(|(_, _, row)| row.clone()).collect();
            let mut s = self.reports().state();
            let status = frame(RoomScopedFrameKind::ReportStatusRelay {
                topic,
                entries: BoundedVec::new(entries).expect("status page"),
                ext: Default::default(),
            });
            let admitted = self.admit_report(&mut s, status, &[]);
            for (id, hash, _) in page {
                if admitted {
                    s.statuses.insert(*hash, *id);
                    s.peer(*id).pending_status = Some(*hash);
                }
                // A refused page waits for its row's retry like an unanswered one.
                s.peer(*id).arm(at);
            }
        }
    }
    /// Offers what the peer may lack and asks for what this side still wants.
    pub(in crate::scoped_room::reporting) fn exchange(
        &self,
        topic: RoomScopeId,
        offers: Vec<ReportOffer>,
        at: u64,
    ) {
        let (offers, wants): (Vec<_>, Vec<_>) = {
            let s = self.reports().state();
            let offers = offers.into_iter().filter(|o| {
                s.view
                    .get(&o.id)
                    .is_none_or(|v| !v.holds(o.status) && v.offered != Some(o.status))
            });
            (offers.collect(), s.wants.iter().copied().collect())
        };
        for page in offers.chunks(REPORT_OFFERS) {
            let authors: Vec<_> = page.iter().map(|o| (o.reporter, o.target)).collect();
            let mut s = self.reports().state();
            let admitted = self.admit_report(&mut s, exchange_frame(topic, page, &[]), &authors);
            for o in page {
                let v = s.peer(o.id);
                if admitted {
                    v.offered = Some(o.status);
                }
                if admitted && o.status.is_some() {
                    v.settle();
                } else {
                    v.arm(at);
                }
            }
        }
        for page in wants.chunks(REPORT_WANTS) {
            let mut s = self.reports().state();
            let admitted = self.admit_report(&mut s, exchange_frame(topic, &[], page), &[]);
            for id in page {
                if admitted {
                    s.wants.remove(id);
                }
                s.peer(*id).arm(at);
            }
        }
    }
    pub(in crate::scoped_room::reporting) fn send_receipts(
        &self,
        topic: RoomScopeId,
        mut ids: Vec<ReportId>,
        status: bool,
        retry: Option<u32>,
    ) {
        ids.sort_unstable();
        ids.dedup();
        let ext = ReportReceiptExt {
            status_receipt: status.then_some(true),
            retry_after_ms: retry,
            ..Default::default()
        };
        for part in ids.chunks(REPORT_WANTS) {
            let receipt = frame(RoomScopedFrameKind::ReportReceipt {
                topic,
                reports: BoundedVec::new(part.to_vec()).expect("receipt page"),
                ext: ext.clone(),
            });
            self.admit_report(&mut self.reports().state(), receipt, &[]);
        }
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
        // Knowledge is permission-dependent. Rates and backoff are not.
        s.wants.clear();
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
