use super::*;

pub(super) fn session_context(
    uc: &ScopedRoomUseCases,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
) -> Result<(AccountId, Arc<GovernanceState>), ReportError> {
    uc.with_report_room(room, |local, state| {
        queue.set_report_access(
            local,
            peer,
            state.is_member(local),
            is_report_moderator(&state, local),
            is_report_moderator(&state, peer),
        );
        Ok((local, state))
    })
}

pub(super) fn send_report(queue: &WriterQueue, topic: RoomScopeId, report: ReportBytes) -> bool {
    queue.report_frame(
        RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::ReportRelay {
                topic,
                entries: BoundedVec::new(vec![report]).expect("one report"),
                ext: Default::default(),
            },
        },
        now().unwrap_or(0),
    )
}
pub(super) fn send_statuses(
    queue: &WriterQueue,
    topic: RoomScopeId,
    statuses: Vec<ReportStatusBytes>,
) {
    let entries: Vec<_> = statuses
        .into_iter()
        .filter(|status| {
            let Ok(signed) = status.decode() else {
                return false;
            };
            let Ok(s) = signed.statement.decode() else {
                return false;
            };
            let hash = report_status_id(signed.statement.as_bytes());
            if !queue.reports().has_report(s.report_id)
                || queue.reports().has_version(s.report_id, Some(hash))
                || queue.reports().pending_status(hash).is_some()
            {
                return false;
            }
            queue.reports().sending_status(s.report_id, hash);
            true
        })
        .collect();
    for part in entries.chunks(REPORT_WANTS) {
        queue.report_frame(
            RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReportStatusRelay {
                    topic,
                    entries: BoundedVec::new(part.to_vec()).expect("status page"),
                    ext: Default::default(),
                },
            },
            0,
        );
    }
}
pub(super) fn exchange(
    queue: &WriterQueue,
    topic: RoomScopeId,
    offers: Vec<ReportOffer>,
    want: Vec<ReportId>,
) {
    for (offers, want) in offers
        .chunks(REPORT_OFFERS)
        .map(|part| (part.to_vec(), vec![]))
        .chain(
            want.chunks(REPORT_WANTS)
                .map(|part| (vec![], part.to_vec())),
        )
    {
        queue.report_frame(
            RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReportExchange {
                    topic,
                    offers: BoundedVec::new(offers).expect("offer page"),
                    want: BoundedVec::new(want).expect("want page"),
                    ext: Default::default(),
                },
            },
            0,
        );
    }
}
pub(in crate::scoped_room) async fn session_changed(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    snapshot: bool,
) {
    let app = app.clone();
    let weak = queue.downgrade();
    queue
        .reports()
        .work(move || {
            if let Some(queue) = weak.upgrade() {
                let ids = queue.reports().take_changes(snapshot);
                let _ = offer_changes(&app, room, peer, &queue, ids);
            }
        })
        .await;
}

pub(super) fn offer_changes(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    ids: Option<Vec<ReportId>>,
) -> Result<(), ReportError> {
    let (local, state) = session_context(&app.scoped_rooms(), room, peer, queue)?;
    let local_mod = is_report_moderator(&state, local);
    if !state.is_member(local) || !state.is_member(peer) {
        return Ok(());
    }
    let book = if !is_report_moderator(&state, peer) {
        vec![]
    } else {
        match ids {
            None => app.store().private_report_metadata_page(
                room,
                None,
                now()?,
                hub_store::reporting::MAX_ROOM_ENTRIES,
            )?,
            Some(ids) => ids
                .into_iter()
                .map(|id| {
                    app.store()
                        .private_report_meta(room, id)
                        .map(|m| m.map(|m| (id, m)))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect(),
        }
    };
    let moderators = state.report_moderator_count();
    let mut offers = Vec::new();
    for (id, m) in book {
        if !transport::sharing(local, local_mod, peer, m.reporter, m.target_account)
            || (!local_mod
                && (m
                    .receipts
                    .as_slice()
                    .iter()
                    .filter(|id| recipient(&state, **id, m.target_account))
                    .count()
                    >= required(&state, moderators, local, m.target_account)))
        {
            continue;
        }
        let status = app
            .store()
            .private_report_status(room, id)?
            .map(|r| r.decode().map(|s| report_status_id(s.statement.as_bytes())))
            .transpose()?;
        let known = queue.reports().has_version(id, status);
        if !known && queue.reports().offer(id, status) {
            offers.push(ReportOffer {
                id,
                reporter: m.reporter,
                target: m.target_account,
                status,
            });
        }
    }
    exchange(queue, topic(room)?, offers, queue.reports().take_wants());
    Ok(())
}
pub(in crate::scoped_room) async fn received(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    frame: RoomScopedFrameKind,
) {
    if !queue.reports().accepts(&frame) {
        return;
    }
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: frame,
    };
    let Ok(bytes) = postcard::experimental::serialized_size(&frame) else {
        return;
    };
    if !queue.reports().charge(bytes) {
        return;
    }
    let app = app.clone();
    let weak = queue.downgrade();
    queue
        .reports()
        .work(move || {
            if let Some(queue) = weak.upgrade() {
                let _ =
                    now().and_then(|at| receive_stored(&app, room, peer, &queue, frame.kind, at));
            }
        })
        .await;
}
pub(super) fn receive_stored(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    frame: RoomScopedFrameKind,
    at: u64,
) -> Result<(), ReportError> {
    let uc = app.scoped_rooms();
    let (local, state) = session_context(&uc, room, peer, queue)?;
    if !state.is_member(peer) || !state.is_member(local) {
        return Err(ReportError::Denied);
    }
    let incoming = Incoming {
        uc,
        room,
        peer,
        queue,
        local,
        state,
        at,
    };
    match frame {
        RoomScopedFrameKind::ReportExchange {
            topic,
            offers,
            want,
            ..
        } => incoming.exchange(topic, offers.into_inner(), want.into_inner()),
        RoomScopedFrameKind::ReportRelay { topic, entries, .. } => {
            incoming.reports(topic, entries.into_inner())
        }
        RoomScopedFrameKind::ReportStatusRelay { topic, entries, .. } => {
            incoming.statuses(topic, entries.into_inner())
        }
        RoomScopedFrameKind::ReportReceipt {
            topic,
            reports,
            ext,
        } => incoming.receipts(topic, reports.into_inner(), ext),
        _ => Ok(()),
    }
}
pub(super) fn send_receipts(
    queue: &WriterQueue,
    topic: RoomScopeId,
    mut ids: Vec<ReportId>,
    status: bool,
    retry: Option<u32>,
) {
    ids.sort_unstable();
    ids.dedup();
    let mut ext = ReportReceiptExt::default();
    ext.status_receipt = status.then_some(true);
    ext.retry_after_ms = retry;
    for part in ids.chunks(REPORT_WANTS) {
        queue.report_frame(
            RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::ReportReceipt {
                    topic,
                    reports: BoundedVec::new(part.to_vec()).expect("receipt page"),
                    ext: ext.clone(),
                },
            },
            0,
        );
    }
}
