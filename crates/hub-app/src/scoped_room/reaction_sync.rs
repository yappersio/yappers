//! #51: how reaction states travel between session peers.
//!
//! - **Live**: a state this device authors goes, after a 2 s debounce, to
//!   every session peer reading its channel (`ReactionStates`); nothing goes
//!   when the toggles end where they began. A state taken from a peer is
//!   forwarded to every other such peer, at most [`FORWARDS_PER_WINDOW`] per
//!   [`FORWARD_WINDOW`] per (channel, reactor): past that it is kept, and
//!   the next forward in the room carries its latest state. No timer runs
//!   for it.
//! - **Pages**: a history page this device serves is followed by the states
//!   of the messages it carries.
//! - **Wants**: a page this device reads asks up to [`WANT_PEERS`] peers for
//!   the states of its messages (`ReactionStatesWant`), each message at most
//!   once per [`WANT_INTERVAL`].

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scoped_reaction::RoomScopedReactionState,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_REACTION_STATES, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedReactionStates, RoomScopedReactionTargets,
    },
    wire::WireVersion,
};

use super::{index, reaction_states, writer::WriterQueue};
use crate::HubApp;

/// How long an authored state waits before it is sent.
pub(super) const DEBOUNCE: Duration = Duration::from_secs(2);
/// The forward budget of one (channel, reactor).
const FORWARDS_PER_WINDOW: usize = 10;
const FORWARD_WINDOW: Duration = Duration::from_secs(5);
/// A message's states are asked for at most once per this.
const WANT_INTERVAL: Duration = Duration::from_secs(60);
/// The peers one want goes to.
const WANT_PEERS: usize = 2;
/// The messages remembered as asked for; past it the oldest go.
const WANTS_KEPT: usize = 4_096;

type Key = (RoomId, RoomScopeId, RoomOperationId);

#[derive(Default)]
struct Inner {
    /// Per authored (room, topic, target): the emoji set last sent and the
    /// generation of the pending send.
    debounce: BTreeMap<Key, (Vec<String>, u64)>,
    generation: u64,
    /// Per (room, topic, reactor): when its last forwards went.
    forwards: BTreeMap<(RoomId, RoomScopeId, AccountId), VecDeque<Instant>>,
    /// Per room: the (topic, target, reactor) held back by the budget.
    held: BTreeMap<RoomId, BTreeSet<(RoomScopeId, RoomOperationId, AccountId)>>,
    /// When each (room, target) was last asked for.
    wanted: BTreeMap<(RoomId, RoomOperationId), Instant>,
}

/// The runtime's reaction outbox (see the module doc).
#[derive(Default)]
pub(super) struct ReactionOutbox {
    inner: Mutex<Inner>,
}

impl ReactionOutbox {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// `states` of `topic` as frames: ascending by (target, reactor), one per
/// key, [`ROOM_SCOPED_SESSION_REACTION_STATES`] per frame.
pub(super) fn state_frames(
    topic: RoomScopeId,
    mut states: Vec<RoomScopedReactionState>,
) -> Vec<RoomScopedFrame> {
    let key = |state: &RoomScopedReactionState| {
        (
            state.unsigned.target_create_operation_id,
            state.unsigned.reactor_account_id,
        )
    };
    states.sort_by_key(key);
    states.dedup_by_key(|state| key(state));
    states
        .chunks(ROOM_SCOPED_SESSION_REACTION_STATES)
        .filter_map(|chunk| RoomScopedReactionStates::new(chunk.to_vec()).ok())
        .map(|states| frame(RoomScopedFrameKind::ReactionStates { topic, states }))
        .collect()
}

fn send(queue: &WriterQueue, frames: &[RoomScopedFrame]) {
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame.clone()) {
            tracing::debug!(?error, "scoped reactions: a frame did not encode");
        }
    }
}

/// Sends `states` of `topic` to every session peer reading it but `except`.
fn broadcast(
    app: &HubApp,
    room_id: RoomId,
    topic: RoomScopeId,
    states: Vec<RoomScopedReactionState>,
    except: Option<AccountId>,
) {
    if states.is_empty() {
        return;
    }
    let frames = state_frames(topic, states);
    for (_, queue) in app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, except)
    {
        send(&queue, &frames);
    }
}

/// The local account authored `state` on `target`, whose set was `before`
/// (sorted) when the toggles began: sent after [`DEBOUNCE`], unless the
/// set is `before` again by then. Without a runtime it goes at once.
pub(super) fn authored(
    app: &Arc<HubApp>,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
    before: Vec<String>,
) {
    let key = (room_id, topic, target);
    let generation = {
        let mut inner = app.scoped_room_runtime.reaction_outbox().inner();
        inner.generation += 1;
        let generation = inner.generation;
        let sent = inner.debounce.remove(&key).map_or(before, |(sent, _)| sent);
        inner.debounce.insert(key, (sent, generation));
        generation
    };
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        flush_authored(app, key, generation);
        return;
    };
    let app = Arc::clone(app);
    handle.spawn(async move {
        tokio::time::sleep(DEBOUNCE).await;
        flush_authored(&app, key, generation);
    });
}

/// Sends the local account's state of `key` unless a later toggle took the
/// send over, or its set is the one last sent.
fn flush_authored(app: &HubApp, key: Key, generation: u64) {
    let (room_id, topic, target) = key;
    let sent = {
        let mut inner = app.scoped_room_runtime.reaction_outbox().inner();
        match inner.debounce.get(&key) {
            Some((_, pending)) if *pending == generation => {}
            _ => return,
        }
        inner.debounce.remove(&key).map(|(sent, _)| sent)
    };
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let Ok(Some(own)) = reaction_states::stored(app.store(), topic, target, local) else {
        return;
    };
    let mut now: Vec<String> = own.set.iter().map(|(emoji, _)| emoji.clone()).collect();
    now.sort();
    if sent.as_ref() == Some(&now) {
        return;
    }
    broadcast(app, room_id, topic, vec![own.record], None);
}

/// Forwards `taken`, states a peer `from` sent and this device took, within
/// the forward budget, with whatever the budget held back before and allows
/// now (see the module doc).
pub(super) fn forward(
    app: &HubApp,
    room_id: RoomId,
    taken: Vec<RoomScopedReactionState>,
    from: Option<AccountId>,
) {
    let now = Instant::now();
    let mut by_topic: BTreeMap<RoomScopeId, Vec<RoomScopedReactionState>> = BTreeMap::new();
    let mut retry = Vec::new();
    {
        let mut inner = app.scoped_room_runtime.reaction_outbox().inner();
        let allow = |inner: &mut Inner, topic: RoomScopeId, reactor: AccountId| {
            let sent = inner.forwards.entry((room_id, topic, reactor)).or_default();
            while sent
                .front()
                .is_some_and(|at| now.duration_since(*at) >= FORWARD_WINDOW)
            {
                sent.pop_front();
            }
            if sent.len() >= FORWARDS_PER_WINDOW {
                return false;
            }
            sent.push_back(now);
            true
        };
        for state in taken {
            let Ok(topic) = state.unsigned.topic() else {
                continue;
            };
            let reactor = state.unsigned.reactor_account_id;
            if allow(&mut inner, topic, reactor) {
                by_topic.entry(topic).or_default().push(state);
            } else {
                let target = state.unsigned.target_create_operation_id;
                inner
                    .held
                    .entry(room_id)
                    .or_default()
                    .insert((topic, target, reactor));
            }
        }
        if let Some(held) = inner.held.remove(&room_id) {
            let mut kept = BTreeSet::new();
            for (topic, target, reactor) in held {
                if allow(&mut inner, topic, reactor) {
                    retry.push((topic, target, reactor));
                } else {
                    kept.insert((topic, target, reactor));
                }
            }
            if !kept.is_empty() {
                inner.held.insert(room_id, kept);
            }
        }
        inner.forwards.retain(|_, sent| {
            sent.back()
                .is_some_and(|at| now.duration_since(*at) < FORWARD_WINDOW)
        });
    }
    for (topic, target, reactor) in retry {
        if let Ok(Some(stored)) = reaction_states::stored(app.store(), topic, target, reactor) {
            by_topic.entry(topic).or_default().push(stored.record);
        }
    }
    for (topic, states) in by_topic {
        broadcast(app, room_id, topic, states, from);
    }
}

/// Answers `peer`'s want, or follows a page this device served it: the
/// states it holds of `targets` in `topic` whose messages the peer's history
/// shows, on `queue`.
pub(super) fn serve(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    topic: RoomScopeId,
    targets: &[RoomOperationId],
) {
    let channel = super::governance::state(app, room_id)
        .ok()
        .and_then(|state| {
            state
                .channels()
                .map(|(channel_id, _)| channel_id)
                .find(|channel_id| {
                    index::channel_topic(room_id, *channel_id).is_ok_and(|t| t == topic)
                })
        });
    let Some(channel_id) = channel else {
        return;
    };
    match app
        .scoped_rooms()
        .reaction_states_for(room_id, channel_id, peer, targets)
    {
        Ok(records) => send(queue, &state_frames(topic, records)),
        Err(error) => tracing::debug!(?error, "scoped reactions: states were not read"),
    }
}

/// A page of `channel_id` this device reads shows `targets`: asks up to
/// [`WANT_PEERS`] session peers reading it for their states, of each message
/// not asked for within [`WANT_INTERVAL`].
pub(super) fn want(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    targets: &[RoomOperationId],
) {
    let Ok(topic) = index::channel_topic(room_id, channel_id) else {
        return;
    };
    let queues = app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, None);
    if queues.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut asked: Vec<RoomOperationId> = {
        let mut inner = app.scoped_room_runtime.reaction_outbox().inner();
        let asked = targets
            .iter()
            .copied()
            .filter(|target| {
                inner
                    .wanted
                    .get(&(room_id, *target))
                    .is_none_or(|at| now.duration_since(*at) >= WANT_INTERVAL)
            })
            .collect::<Vec<_>>();
        for target in &asked {
            inner.wanted.insert((room_id, *target), now);
        }
        while inner.wanted.len() > WANTS_KEPT {
            let oldest = inner
                .wanted
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                inner.wanted.remove(&oldest);
            }
        }
        asked
    };
    if asked.is_empty() {
        return;
    }
    asked.sort_unstable();
    asked.dedup();
    let frames: Vec<RoomScopedFrame> = asked
        .chunks(ROOM_SCOPED_SESSION_REACTION_STATES)
        .filter_map(|chunk| RoomScopedReactionTargets::new(chunk.to_vec()).ok())
        .map(|targets| frame(RoomScopedFrameKind::ReactionStatesWant { topic, targets }))
        .collect();
    for (_, queue) in queues.into_iter().take(WANT_PEERS) {
        send(&queue, &frames);
    }
}
