use super::*;

use super::maintenance::{Maintenance, Request};
use std::sync::{OnceLock, Weak};

pub(super) const HISTORY_LIMIT: usize = 128;
pub(super) struct ReportMemo {
    state: Weak<GovernanceState>,
    moderator: bool,
    banned: usize,
}
#[derive(Default)]
pub(in crate::scoped_room) struct ReportRuntime {
    pub(super) states: Mutex<privileged_relay::BoundedSet<RoomId, ReportMemo, HISTORY_LIMIT>>,
    pub(super) maintenance: OnceLock<Maintenance>,
    pub(super) work: Arc<Mutex<()>>,
}
impl ReportRuntime {
    pub(in crate::scoped_room) fn forget_history(&self) {
        *self.states.lock().unwrap_or_else(PoisonError::into_inner) = Default::default();
    }
}
impl Drop for ReportRuntime {
    fn drop(&mut self) {
        if let Some(maintenance) = self.maintenance.get() {
            maintenance
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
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
/// Called after a Space governance commit, with no governance mutex held.
pub(in crate::scoped_room) fn permissions_changed(
    app: &HubApp,
    room: RoomId,
    state: &Arc<GovernanceState>,
) {
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let is = is_report_moderator(state, local);
    let runtime = &app.scoped_room_runtime.reporting;
    let previous = {
        let mut states = runtime
            .states
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if states
            .get(&room)
            .is_some_and(|old| old.state.ptr_eq(&Arc::downgrade(state)))
        {
            return;
        }
        let previous = states.remove(&room);
        if state.is_member(local) {
            states.insert(
                room,
                ReportMemo {
                    state: Arc::downgrade(state),
                    moderator: is,
                    banned: state.banned_account_count(),
                },
            );
        }
        previous
    };
    let was = previous.as_ref().is_some_and(|s| s.moderator);
    update_sessions(app, room, local, state);
    if (was && !is)
        || previous
            .as_ref()
            .is_none_or(|s| s.banned != state.banned_account_count())
    {
        let request = Request {
            local,
            purge: was && !is,
            invalidate: previous.is_none() || was != is,
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            runtime
                .maintenance
                .get_or_init(|| Maintenance::new(app))
                .request(room, request);
        } else {
            let _guard = runtime.work.lock().unwrap_or_else(PoisonError::into_inner);
            super::maintenance::clean(
                app.store(),
                &app.state_invalidations,
                room,
                request,
                app.scoped_room_runtime.governances().current_state(room),
            );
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
