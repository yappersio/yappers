//! Rooms an "Add a bot" join was cut off for (`crate::add`): the join's
//! acceptance is out, so the room may still admit the bot later, never
//! verified. Each such room has a watch while the bot runs; the set itself is
//! kept on disk, so a restart, or a watch reaching its deadline, still leaves
//! a room the cut-off join landed in.
//!
//! Who takes a room over -- an owner's or the operator's `join_space`, or a
//! later add of the same room -- claims it: the watch ends and the room leaves
//! the set. A per-room lock orders a claim against a watch's leave, so a
//! leave never lands after the claim it lost to.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

/// The file the cut-off rooms are kept in, in the bot's account folder.
pub const CUT_OFF_FILE: &str = "bot-add-cut-off-rooms.json";

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cut-off rooms of one bot.
pub struct CutOffRooms {
    path: PathBuf,
    state: Mutex<State>,
    locks: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

#[derive(Default)]
struct State {
    /// Every cut-off room not yet resolved, as kept on disk.
    rooms: BTreeSet<String>,
    /// The watch running for a room: its id and abort handle.
    watches: BTreeMap<String, (u64, tokio::task::AbortHandle)>,
    next: u64,
}

/// See [`CutOffRooms::scope`].
pub struct LockScope<'a> {
    rooms: &'a CutOffRooms,
    room: String,
}

impl Drop for LockScope<'_> {
    fn drop(&mut self) {
        self.rooms.prune(&self.room);
    }
}

/// What [`CutOffRooms::claim`] took over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claimed(pub bool);

impl CutOffRooms {
    /// The set kept at `dir`/[`CUT_OFF_FILE`]; an unreadable file reads as
    /// empty.
    pub fn open(dir: &std::path::Path) -> Self {
        let path = dir.join(CUT_OFF_FILE);
        let rooms = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<BTreeSet<String>>(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            state: Mutex::new(State {
                rooms,
                ..State::default()
            }),
            locks: Mutex::new(BTreeMap::new()),
        }
    }

    fn save(&self, rooms: &BTreeSet<String>) {
        let written = serde_json::to_vec(rooms)
            .map_err(|error| error.to_string())
            .and_then(|bytes| crate::files::private_write(&self.path, &bytes));
        if let Err(error) = written {
            tracing::warn!(%error, "bot add: the cut-off rooms could not be saved");
        }
    }

    /// The lock that orders claims of `room` against its watch's leave.
    /// Take a [`Self::scope`] for the room first: when it drops, after the
    /// lock and its guard, the room's entry goes unless someone else holds it,
    /// so room ids strangers name never pile up.
    pub fn room_lock(&self, room: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.locks).entry(room.to_owned()).or_default())
    }

    /// Drops `room`'s lock entry when it ends, if no one else holds the lock.
    pub fn scope(&self, room: &str) -> LockScope<'_> {
        LockScope {
            rooms: self,
            room: room.to_owned(),
        }
    }

    fn prune(&self, room: &str) {
        let mut locks = lock(&self.locks);
        if locks
            .get(room)
            .is_some_and(|held| Arc::strong_count(held) == 1)
        {
            locks.remove(room);
        }
    }

    /// The rooms with a lock entry now.
    #[cfg(test)]
    pub(crate) fn lock_entries(&self) -> usize {
        lock(&self.locks).len()
    }

    /// Every unresolved cut-off room, as kept.
    pub fn rooms(&self) -> Vec<String> {
        lock(&self.state).rooms.iter().cloned().collect()
    }

    /// Notes `room` as cut off and gives a fresh watch id for it.
    pub fn begin(&self, room: &str) -> u64 {
        let mut state = lock(&self.state);
        state.next += 1;
        if state.rooms.insert(room.to_owned()) {
            self.save(&state.rooms);
        }
        state.next
    }

    /// Registers watch `id`'s task for `room`, ending an older one.
    pub fn watching(&self, room: &str, id: u64, task: tokio::task::AbortHandle) {
        if let Some((_, older)) = lock(&self.state)
            .watches
            .insert(room.to_owned(), (id, task))
        {
            older.abort();
        }
    }

    /// Whether watch `id` is still the one for `room`.
    pub fn is_current(&self, room: &str, id: u64) -> bool {
        lock(&self.state)
            .watches
            .get(room)
            .is_some_and(|(current, _)| *current == id)
    }

    /// Watch `id` resolved `room` (left it, or found it never landed): the
    /// room leaves the set. False when another took the room over first.
    pub fn resolve(&self, room: &str, id: u64) -> bool {
        let mut state = lock(&self.state);
        if state
            .watches
            .get(room)
            .is_none_or(|(current, _)| *current != id)
        {
            return false;
        }
        state.watches.remove(room);
        if state.rooms.remove(room) {
            self.save(&state.rooms);
        }
        true
    }

    /// Takes `room` over: its watch ends and it leaves the set. Says whether
    /// it was cut off. The caller holds [`Self::room_lock`].
    pub fn claim(&self, room: &str) -> Claimed {
        let mut state = lock(&self.state);
        let watched = match state.watches.remove(room) {
            Some((_, watch)) => {
                watch.abort();
                true
            }
            None => false,
        };
        let kept = state.rooms.remove(room);
        if kept {
            self.save(&state.rooms);
        }
        Claimed(watched || kept)
    }

    /// Ends every watch, keeping the set for the next start. Answers the
    /// rooms they watched.
    pub fn stop(&self) -> Vec<String> {
        let watches = std::mem::take(&mut lock(&self.state).watches);
        watches
            .into_iter()
            .map(|(room, (_, watch))| {
                watch.abort();
                room
            })
            .collect()
    }
}
