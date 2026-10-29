use super::*;
use hub_store::reporting::ReportMaintenance;
use std::{collections::VecDeque, sync::Condvar};

pub(super) const PENDING_ROOMS: usize = 128;
#[derive(Clone, Copy)]
pub(super) struct Request {
    pub local: AccountId,
    pub purge: bool,
    pub invalidate: bool,
}
pub(super) struct Maintenance {
    pub pending: Arc<Mutex<Option<VecDeque<(RoomId, Request)>>>>,
    changed: Arc<Condvar>,
    #[cfg(test)]
    pub gate: Arc<Mutex<()>>,
    #[cfg(test)]
    pub running: Arc<std::sync::atomic::AtomicBool>,
}
impl Maintenance {
    pub(super) fn new(app: &HubApp) -> Self {
        let pending = Arc::new(Mutex::new(Some(VecDeque::<(RoomId, Request)>::new())));
        let changed = Arc::new(Condvar::new());
        let (requests, wake) = (pending.clone(), changed.clone());
        let store = Arc::downgrade(&app.store);
        let governances = Arc::downgrade(app.scoped_room_runtime.governances());
        let publisher = Arc::downgrade(&app.state_invalidations);
        let seen = Arc::downgrade(&app.scoped_room_runtime.reporting.seen);
        #[cfg(test)]
        let gate = Arc::new(Mutex::new(()));
        #[cfg(test)]
        let pause = gate.clone();
        #[cfg(test)]
        let running = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(test)]
        let active = running.clone();
        std::thread::spawn(move || {
            loop {
                let pending = requests.lock().unwrap_or_else(PoisonError::into_inner);
                let mut pending = wake
                    .wait_while(pending, |p| p.as_ref().is_some_and(VecDeque::is_empty))
                    .unwrap_or_else(PoisonError::into_inner);
                let Some((room, request)) = pending.as_mut().and_then(VecDeque::pop_front) else {
                    return;
                };
                #[cfg(test)]
                active.store(true, std::sync::atomic::Ordering::SeqCst);
                wake.notify_all();
                drop(pending);
                #[cfg(test)]
                let _pause = pause.lock().unwrap_or_else(PoisonError::into_inner);
                let (Some(store), Some(publisher)) = (store.upgrade(), publisher.upgrade()) else {
                    return;
                };
                let state = governances.upgrade().and_then(|g| g.current_state(room));
                let complete = clean(&store, &publisher, room, request, state);
                if let Some(seen) = seen.upgrade() {
                    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                    if complete {
                        seen.insert(room, ());
                    } else {
                        seen.remove(&room);
                    }
                }
                #[cfg(test)]
                active.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        });
        Self {
            pending,
            changed,
            #[cfg(test)]
            gate,
            #[cfg(test)]
            running,
        }
    }
    pub(super) fn request(&self, room: RoomId, request: Request) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let rooms = pending.as_mut().expect("dispatcher lives during admission");
            if let Some((_, held)) = rooms.iter_mut().find(|(id, _)| *id == room) {
                held.local = request.local;
                held.purge |= request.purge;
                held.invalidate |= request.invalidate;
                return;
            }
            if rooms.len() < PENDING_ROOMS {
                rooms.push_back((room, request));
                self.changed.notify_all();
                return;
            }
            pending = self
                .changed
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}
impl Drop for Maintenance {
    fn drop(&mut self) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.changed.notify_all();
    }
}

fn clean(
    store: &hub_store::Store,
    publisher: &crate::state_invalidation::StateInvalidationPublisher,
    room: RoomId,
    request: Request,
    state: Option<Arc<GovernanceState>>,
) -> bool {
    if state.is_none() && !request.purge {
        return false;
    }
    let moderator = state
        .as_ref()
        .is_some_and(|s| is_report_moderator(s, request.local));
    let banned: Vec<_> = state
        .as_ref()
        .map(|s| s.banned_accounts().collect())
        .unwrap_or_default();
    let result = store.maintain_private_reports(
        Some(room),
        now().unwrap_or(0),
        &banned,
        (request.purge || !moderator).then_some(request.local),
    );
    let success = result.is_ok();
    if result.is_ok_and(|change| change == ReportMaintenance::ReportsChanged || request.invalidate)
    {
        let _ = publisher.publish(
            request.local,
            [StateInvalidationScope::SpaceReports { room_id: room }],
        );
    }
    success
}
