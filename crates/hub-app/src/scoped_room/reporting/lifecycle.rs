use super::*;

use super::maintenance::{Maintenance, Request};

pub(super) fn invalidate_reports(app: &HubApp, room: RoomId, changed: Option<ReportId>) {
    if let Some(id) = changed {
        for (_, queue) in app.scoped_room_runtime.viewing().session_queues(room) {
            queue.reports().changed(Some(id));
        }
    }
    if let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) {
        let _ = app.publish_state_invalidation(
            local,
            [StateInvalidationScope::SpaceReports { room_id: room }],
        );
    }
}
/// Compares committed authority. A freshly loaded evaluator (`cold`) also finishes cleanup that
/// a restart interrupted between a governance commit and its maintenance; that check takes only
/// leaf locks and a store read, so any `governance::with` caller may run it.
pub(in crate::scoped_room) fn permissions_changed(
    app: &HubApp,
    room: RoomId,
    before: Option<&GovernanceState>,
    state: &GovernanceState,
    cold: bool,
) {
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let is = is_report_moderator(state, local);
    let access_changed = before.is_some_and(|b| is_report_moderator(b, local) != is);
    if (before.is_none() && !cold)
        || (state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::SPACE)
            && !access_changed)
    {
        return;
    }
    // Only a moderator's book holds other reporters' rows for a ban to compact.
    let banned_changed = is && before.is_some_and(|b| !b.same_banned_accounts(state));
    let cleanup = ((access_changed && !is)
        || banned_changed
        || (cold && (!is || state.banned_account_count() != 0)))
        && app.store().has_private_reports(room).unwrap_or(true);
    if before.is_some() {
        update_sessions(app, room, local, state);
    }
    if cleanup {
        app.scoped_room_runtime
            .report_maintenance
            .get_or_init(|| Maintenance::new(app))
            .request(
                room,
                Request {
                    local,
                    purge: !is,
                    invalidate: access_changed,
                },
            );
    } else if access_changed {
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
            queue.reports().changed(None);
        }
    }
}
