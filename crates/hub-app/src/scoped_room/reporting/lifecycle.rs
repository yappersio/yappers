use super::*;

#[derive(Default)]
pub(in crate::scoped_room) struct ReportRuntime {
    states: Mutex<BTreeMap<RoomId, Arc<GovernanceState>>>,
}
pub(super) fn invalidate_reports(app: &HubApp, room: RoomId, changed: Option<ReportId>) {
    if let Some(id) = changed {
        for (_, queue) in app.scoped_room_runtime.viewing().session_queues(room) {
            queue.report_admitted(Some(id));
        }
    }
    if let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) {
        let _ = app.publish_state_invalidation(
            local,
            [StateInvalidationScope::SpaceReports { room_id: room }],
        );
    }
}
/// Called after a Space governance commit, with no governance mutex held.
pub(in crate::scoped_room) fn permissions_changed(
    app: &HubApp,
    room: RoomId,
    state: &Arc<GovernanceState>,
) {
    let previous = {
        let mut states = app
            .scoped_room_runtime
            .reporting
            .states
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if states.get(&room).is_some_and(|old| Arc::ptr_eq(old, state)) {
            return;
        }
        states.insert(room, state.clone())
    };
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let was = previous
        .as_ref()
        .is_some_and(|s| is_report_moderator(s, local));
    let is = is_report_moderator(state, local);
    update_sessions(app, room, local, state);
    if (was && !is)
        || previous
            .as_ref()
            .is_none_or(|s| s.banned_account_count() != state.banned_account_count())
    {
        let banned: Vec<_> = state.banned_accounts().collect();
        let store = app.store.clone();
        let time = now().unwrap_or(0);
        let publisher = app.state_invalidations.clone();
        let cleanup = move || {
            let changed =
                store.maintain_private_reports(Some(room), time, &banned, (!is).then_some(local));
            if changed.is_ok_and(|changed| changed || was != is) {
                let _ = publisher.publish(
                    local,
                    [StateInvalidationScope::SpaceReports { room_id: room }],
                );
            }
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(cleanup);
        } else {
            cleanup();
        }
    } else if was != is {
        invalidate_reports(app, room, None);
    }
}

fn update_sessions(app: &HubApp, room: RoomId, local: AccountId, state: &GovernanceState) {
    for (peer, queue) in app.scoped_room_runtime.viewing().session_queues(room) {
        if queue.set_report_access(
            local,
            peer,
            state.is_member(local),
            is_report_moderator(state, local),
            is_report_moderator(state, peer),
        ) {
            queue.report_admitted(None);
        }
    }
}
