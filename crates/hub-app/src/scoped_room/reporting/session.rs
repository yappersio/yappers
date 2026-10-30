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

/// Coalesced and never awaited: a full worker leaves the changes for the next tick.
pub(in crate::scoped_room) fn session_changed(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    snapshot: bool,
) {
    if !queue.reports().begin_refresh(snapshot) {
        return;
    }
    let app = app.clone();
    let weak = queue.downgrade();
    let scheduled = queue.reports().try_work(move || {
        if let Some(queue) = weak.upgrade() {
            let ids = queue.reports().take_changes();
            if let Err(error) =
                now().and_then(|at| offer_changes(&app, room, peer, &queue, ids, at))
            {
                tracing::debug!(%error, "report offers skipped");
            }
            queue.reports().finish_refresh(true);
        }
    });
    if !scheduled {
        queue.reports().finish_refresh(false);
    }
}

pub(super) fn offer_changes(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    ids: Option<Vec<ReportId>>,
    at: u64,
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
                at,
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
        // A compacted outbox row has no body left to serve a want.
        if m.state == ReportState::Delivered
            || !transport::sharing(local, local_mod, peer, m.reporter, m.target_account)
        {
            continue;
        }
        if !local_mod {
            let needed = required(&state, moderators, local, m.target_account);
            let counted = m.receipts.as_slice().iter();
            if counted
                .filter(|id| recipient(&state, **id, m.target_account))
                .count()
                >= needed
            {
                // The threshold can fall after the last receipt: such an outbox row is delivered.
                if needed > 0
                    && app
                        .store()
                        .receipt_private_report_by(room, id, local, None, true)?
                {
                    invalidate_reports(app, room, None);
                }
                continue;
            }
        }
        let status = app
            .store()
            .private_report_status(room, id)?
            .map(|r| r.decode().map(|s| report_status_id(s.statement.as_bytes())))
            .transpose()?;
        offers.push(ReportOffer {
            id,
            reporter: m.reporter,
            target: m.target_account,
            status,
        });
    }
    queue.exchange(topic(room)?, offers, at);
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
            if let Some(queue) = weak.upgrade()
                && let Err(error) =
                    now().and_then(|at| receive_stored(&app, room, peer, &queue, frame.kind, at))
            {
                tracing::debug!(%error, "report frame refused");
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
