use super::*;
use std::sync::mpsc::{SyncSender, sync_channel};

const PENDING_ROOMS: usize = 128;
#[derive(Clone, Copy)]
pub(super) struct Request {
    pub local: AccountId,
    pub purge: bool,
    pub invalidate: bool,
}
pub(super) struct Maintenance {
    pub pending: Arc<Mutex<BTreeMap<RoomId, Request>>>,
    sender: SyncSender<RoomId>,
    #[cfg(test)]
    pub running: Arc<std::sync::atomic::AtomicBool>,
}
impl Maintenance {
    pub(super) fn new(app: &HubApp) -> Self {
        let pending = Arc::new(Mutex::new(BTreeMap::<RoomId, Request>::new()));
        let (sender, receiver) = sync_channel(PENDING_ROOMS);
        let requests = pending.clone();
        let store = Arc::downgrade(&app.store);
        let governances = Arc::downgrade(app.scoped_room_runtime.governances());
        let publisher = Arc::downgrade(&app.state_invalidations);
        let work = app.scoped_room_runtime.reporting.work.clone();
        #[cfg(test)]
        let running = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(test)]
        let active = running.clone();
        std::thread::spawn(move || {
            while let Ok(room) = receiver.recv() {
                #[cfg(test)]
                active.store(true, std::sync::atomic::Ordering::SeqCst);
                let request = requests
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&room);
                if let Some(request) = request {
                    let _guard = work.lock().unwrap_or_else(PoisonError::into_inner);
                    let (Some(store), Some(publisher)) = (store.upgrade(), publisher.upgrade())
                    else {
                        break;
                    };
                    let state = governances.upgrade().and_then(|g| g.current_state(room));
                    clean(&store, &publisher, room, request, state);
                }
                #[cfg(test)]
                active.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        });
        Self {
            pending,
            sender,
            #[cfg(test)]
            running,
        }
    }
    pub(super) fn request(&self, room: RoomId, request: Request) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = pending.get_mut(&room) {
            held.local = request.local;
            held.purge |= request.purge;
            held.invalidate |= request.invalidate;
        } else {
            pending.insert(room, request);
            // The consumer receives before taking this mutex, so a full channel can drain.
            if self.sender.send(room).is_err() {
                pending.remove(&room);
            }
        }
    }
}

pub(super) fn clean(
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
    if result.is_ok_and(|changed| changed || request.invalidate) {
        let _ = publisher.publish(
            request.local,
            [StateInvalidationScope::SpaceReports { room_id: room }],
        );
    }
}
