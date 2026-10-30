use super::*;
use hub_store::reporting::ReportMaintenance;
use std::{collections::VecDeque, sync::Condvar};

#[derive(Clone, Copy)]
pub(super) struct Request {
    pub local: AccountId,
    pub purge: bool,
    pub invalidate: bool,
}
/// Each room's coalesced request; `None` once the owner is gone.
type Pending = Arc<Mutex<Option<VecDeque<(RoomId, Request)>>>>;
pub(in crate::scoped_room) struct Maintenance {
    pub(super) pending: Pending,
    changed: Arc<Condvar>,
    #[cfg(test)]
    pub(super) gate: Arc<Mutex<()>>,
    #[cfg(test)]
    pub(super) running: Arc<std::sync::atomic::AtomicBool>,
}
impl Maintenance {
    pub(super) fn new(app: &HubApp) -> Self {
        let pending = Arc::new(Mutex::new(Some(VecDeque::<(RoomId, Request)>::new())));
        let changed = Arc::new(Condvar::new());
        let (requests, wake) = (pending.clone(), changed.clone());
        let store = Arc::downgrade(&app.store);
        let governances = Arc::downgrade(app.scoped_room_runtime.governances());
        let publisher = Arc::downgrade(&app.state_invalidations);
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
                drop(pending);
                #[cfg(test)]
                let _pause = pause.lock().unwrap_or_else(PoisonError::into_inner);
                let (Some(store), Some(publisher)) = (store.upgrade(), publisher.upgrade()) else {
                    return;
                };
                let state = governances.upgrade().and_then(|g| g.current_state(room));
                clean(&store, &publisher, room, request, state);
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
    /// Never waits: requests coalesce per room, and only rooms with an evaluator ask.
    pub(super) fn request(&self, room: RoomId, request: Request) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let rooms = pending
            .as_mut()
            .expect("the dispatcher outlives its owner's requests");
        if let Some((_, held)) = rooms.iter_mut().find(|(id, _)| *id == room) {
            held.local = request.local;
            held.purge |= request.purge;
            held.invalidate |= request.invalidate;
        } else {
            rooms.push_back((room, request));
        }
        self.changed.notify_all();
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
) {
    if state.is_none() && !request.purge {
        return;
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
    // A failed purge runs again when the room's evaluator next loads.
    if let Err(error) = &result {
        tracing::warn!(%error, "report maintenance failed");
    }
    if result.is_ok_and(|change| change == ReportMaintenance::ReportsChanged || request.invalidate)
    {
        let _ = publisher.publish(
            request.local,
            [StateInvalidationScope::SpaceReports { room_id: room }],
        );
    }
}
