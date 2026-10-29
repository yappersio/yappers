use super::*;

use super::maintenance::{Maintenance, Request};
use std::sync::OnceLock;

pub(super) const HISTORY_LIMIT: usize = 128;

#[derive(Default)]
pub(in crate::scoped_room) struct ReportRuntime {
    pub(super) seen: Mutex<privileged_relay::BoundedSet<RoomId, (), HISTORY_LIMIT>>,
    pub(super) maintenance: OnceLock<Maintenance>,
}
impl ReportRuntime {
    pub(in crate::scoped_room) fn forget_history(&self) {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Default::default();
    }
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
/// Compare committed authority; cold observations only schedule privacy cleanup.
pub(in crate::scoped_room) fn permissions_changed(
    app: &HubApp,
    room: RoomId,
    before: Option<&GovernanceState>,
    state: &GovernanceState,
) {
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let is = is_report_moderator(state, local);
    let access_changed = before.is_some_and(|b| is_report_moderator(b, local) != is);
    if state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::SPACE)
        && !access_changed
    {
        return;
    }
    let runtime = &app.scoped_room_runtime.reporting;
    let cold = {
        let mut seen = runtime.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let cold = !seen.contains(&room);
        seen.insert(room, ());
        cold
    };
    if before.is_none() && !cold {
        return;
    }
    let banned_changed =
        before.is_some_and(|b| b.banned_account_count() != state.banned_account_count());
    update_sessions(app, room, local, state);
    // Finish privacy cleanup interrupted between the governance commit and maintenance.
    let cold_cleanup = cold && (!is || state.banned_account_count() != 0);
    if (access_changed && !is) || banned_changed || cold_cleanup {
        let request = Request {
            local,
            purge: !is,
            invalidate: access_changed,
        };
        app.scoped_room_runtime
            .reporting
            .maintenance
            .get_or_init(|| Maintenance::new(app))
            .request(room, request);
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
            queue.report_admitted(None);
        }
    }
}
