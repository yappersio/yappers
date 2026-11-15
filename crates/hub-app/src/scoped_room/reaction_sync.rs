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
//! - **Wants**: a want (`ReactionStatesWant`) names messages, each with a
//!   summary of the states this device holds of it; the peer answers only
//!   those whose summary differs from its own. A session asks its peer about
//!   the newest messages of the channels both read as it starts
//!   ([`session_started`]), so a state missed live arrives as sessions
//!   rotate; a page this device reads asks up to [`WANT_PEERS`] peers, each
//!   message at most once per [`WANT_INTERVAL`].

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scoped_control::RoomChannelType,
    room_scoped_reaction::RoomScopedReactionState,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_REACTION_STATES, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedReactionContinuation, RoomScopedReactionCursor, RoomScopedReactionStates,
        RoomScopedReactionSummary, RoomScopedReactionTargets,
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
/// The peers a read's want goes to: a few, so one of them likely holds what
/// the device missed, while a read stays a handful of small frames.
const WANT_PEERS: usize = 4;
/// The text channels a session start asks about, the most recently written
/// first: what a device opens next, bounded however many channels a Space
/// has.
const SESSION_WANT_CHANNELS: usize = 16;
/// The newest messages of each such channel a session start asks about: a
/// screen of a channel, half a want frame. With [`SESSION_WANT_CHANNELS`]
/// at most 512 summaries of 52 bytes, about 27 KB, per session start.
const SESSION_WANT_TARGETS: usize = 32;
/// The states a session may be answered at once: a session start's wants
/// (at most [`SESSION_WANT_CHANNELS`]) take at most this, about 150 KB, so
/// a message with thousands of reactors never costs a rotation megabytes;
/// continuations resume after the budget refills.
const ANSWER_BURST: u64 = 512;
/// The states per second a session's [`AnswerBudget`] refills with.
const ANSWER_RATE: u64 = 32;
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
        .map(|states| {
            frame(RoomScopedFrameKind::ReactionStates {
                topic,
                states,
                next: None,
            })
        })
        .collect()
}

fn send(queue: &WriterQueue, frames: &[RoomScopedFrame]) {
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame.clone()) {
            tracing::debug!(?error, "scoped reactions: a frame did not encode");
        }
    }
}

/// Sends `states` of `topic` to every session reading it but session `except`.
fn broadcast(
    app: &HubApp,
    room_id: RoomId,
    topic: RoomScopeId,
    states: Vec<RoomScopedReactionState>,
    except: Option<u64>,
) {
    if states.is_empty() {
        return;
    }
    let frames = state_frames(topic, states);
    for (_, queue) in app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, None, except)
    {
        send(&queue, &frames);
    }
}

/// The local account authored `state` on `target`, whose set was `before`
/// (sorted) when the toggles began: sent after [`DEBOUNCE`], unless the
/// set is `before` again by then. Without a runtime it goes at once. The
/// wait keeps no hold on the app: a send due after it closed is dropped.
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
    let app = Arc::downgrade(app);
    handle.spawn(async move {
        tokio::time::sleep(DEBOUNCE).await;
        if let Some(app) = app.upgrade() {
            flush_authored(&app, key, generation);
        }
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
    from: Option<u64>,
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

/// What one session may still be answered, in states: [`ANSWER_BURST`] at
/// once, refilled at [`ANSWER_RATE`] per second, read lazily when asked --
/// no timer runs for it.
pub(super) struct AnswerBudget {
    tokens: u64,
    at: Option<tokio::time::Instant>,
}

impl Default for AnswerBudget {
    fn default() -> Self {
        Self {
            tokens: ANSWER_BURST,
            at: None,
        }
    }
}

impl AnswerBudget {
    /// Takes at most `wanted` states from the budget; returns how many.
    pub(super) fn take(&mut self, wanted: usize, now: tokio::time::Instant) -> usize {
        let at = self.at.get_or_insert(now);
        let seconds = now.saturating_duration_since(*at).as_secs();
        self.tokens = self
            .tokens
            .saturating_add(seconds.saturating_mul(ANSWER_RATE))
            .min(ANSWER_BURST);
        *at += Duration::from_secs(seconds);
        let taken = self.tokens.min(u64::try_from(wanted).unwrap_or(u64::MAX));
        self.tokens -= taken;
        usize::try_from(taken).unwrap_or(0)
    }
}

/// The channel of `room_id` whose topic is `topic`, if this device knows it.
fn channel_of(app: &HubApp, room_id: RoomId, topic: RoomScopeId) -> Option<RoomChannelId> {
    super::governance::state(app, room_id)
        .ok()
        .and_then(|state| {
            state
                .channels()
                .map(|(channel_id, _)| channel_id)
                .find(|channel_id| {
                    index::channel_topic(room_id, *channel_id).is_ok_and(|t| t == topic)
                })
        })
}

/// Answers `peer` with the states this device holds of `targets` in
/// `topic` whose messages the peer's history shows: of each target whose
/// summary differs from the one the peer sent, or of each without one (a
/// history page served), at most [`ROOM_SCOPED_SESSION_REACTION_STATES`] and what
/// `budget` allows. Equal summaries answer nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn serve(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    topic: RoomScopeId,
    targets: &[(RoomOperationId, Option<reaction_states::Summary>)],
    budget: &mut AnswerBudget,
    cursor: Option<RoomScopedReactionCursor>,
) {
    let Some(channel_id) = channel_of(app, room_id, topic) else {
        return;
    };
    // History pushes can name more targets than a want; each chunk resumes independently.
    for targets in targets.chunks(ROOM_SCOPED_SESSION_REACTION_STATES) {
        let mut differing: Vec<_> = targets
            .iter()
            .filter_map(|(target, theirs)| {
                let ours = reaction_states::summary(app.store(), topic, *target).ok()?;
                if cursor.is_some_and(|cursor| *target < cursor.target)
                    || ours.0 == 0
                    || theirs.is_some_and(|theirs| theirs == ours)
                {
                    return None;
                }
                let (count, digest) = theirs.unwrap_or_default();
                Some(RoomScopedReactionSummary {
                    target: *target,
                    count,
                    digest,
                })
            })
            .collect();
        differing.sort_unstable_by_key(|summary| summary.target);
        differing.dedup_by_key(|summary| summary.target);
        let ids: Vec<_> = differing.iter().map(|summary| summary.target).collect();
        let allowed = budget.take(
            ROOM_SCOPED_SESSION_REACTION_STATES,
            tokio::time::Instant::now(),
        );
        let mut records = match app.scoped_rooms().reaction_states_for(
            room_id,
            channel_id,
            peer,
            &ids,
            (cursor, allowed + 1),
        ) {
            Ok(records) => records,
            Err(error) => {
                budget.tokens += allowed as u64;
                tracing::debug!(?error, "scoped reactions: states were not read");
                continue;
            }
        };
        // Refund unused capacity; storage decoded at most a page and one lookahead.
        budget.tokens += allowed.saturating_sub(records.len().min(allowed)) as u64;
        let next = records
            .get(allowed)
            .map(|record| RoomScopedReactionContinuation {
                cursor: RoomScopedReactionCursor {
                    target: record.unsigned.target_create_operation_id,
                    reactor: record.unsigned.reactor_account_id,
                },
                targets: RoomScopedReactionTargets::new(differing).expect("bounded target chunk"),
            });
        records.truncate(allowed);
        if records.is_empty() && next.is_none() {
            continue;
        }
        send(
            queue,
            &[frame(RoomScopedFrameKind::ReactionStates {
                topic,
                states: RoomScopedReactionStates::new(records).expect("bounded page"),
                next,
            })],
        );
    }
}

/// `targets` of `topic` as want frames, each carrying this device's summary.
fn want_frames(
    app: &HubApp,
    topic: RoomScopeId,
    mut targets: Vec<RoomOperationId>,
) -> Vec<RoomScopedFrame> {
    targets.sort_unstable();
    targets.dedup();
    let store = app.store();
    let summaries: Vec<RoomScopedReactionSummary> = targets
        .into_iter()
        .filter_map(|target| {
            let (count, digest) = reaction_states::summary(store, topic, target).ok()?;
            Some(RoomScopedReactionSummary {
                target,
                count,
                digest,
            })
        })
        .collect();
    summaries
        .chunks(ROOM_SCOPED_SESSION_REACTION_STATES)
        .filter_map(|chunk| RoomScopedReactionTargets::new(chunk.to_vec()).ok())
        .map(|targets| {
            frame(RoomScopedFrameKind::ReactionStatesWant {
                topic,
                targets,
                cursor: None,
                ext: Default::default(),
            })
        })
        .collect()
}

/// A session with `peer` started, or the peer came to read `gained`
/// topics: asks it, by summary, about the newest
/// [`SESSION_WANT_TARGETS`] messages of each of at most
/// [`SESSION_WANT_CHANNELS`] text channels both read -- the most recently
/// written first. A peer holding the same states answers nothing, so a
/// steady state costs these small frames alone; one holding others answers
/// within its [`AnswerBudget`]. This is how a state a device missed live --
/// offline, without a session to its holders, or sent while the author had
/// none -- reaches it, as sessions rotate.
pub(super) fn session_started(
    app: &HubApp,
    room_id: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    gained: Option<&BTreeSet<RoomScopeId>>,
) {
    let Ok(state) = super::governance::state(app, room_id) else {
        return;
    };
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let mut channels: Vec<((u64, RoomOperationId), RoomChannelId, RoomScopeId)> = state
        .channels()
        .filter(|(channel_id, channel)| {
            channel.channel_type == RoomChannelType::TEXT
                && state.channel_history(local, *channel_id).is_some()
                && state.channel_history(peer, *channel_id).is_some()
        })
        .filter_map(|(channel_id, _)| {
            let topic = index::channel_topic(room_id, channel_id).ok()?;
            if gained.is_some_and(|gained| !gained.contains(&topic)) {
                return None;
            }
            let newest =
                index::newest_listed(app.store(), room_id, channel_id, u64::MAX).ok()??;
            Some((newest, channel_id, topic))
        })
        .collect();
    channels.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    for (_, channel_id, topic) in channels.into_iter().take(SESSION_WANT_CHANNELS) {
        let Ok(targets) =
            index::newest_creates(app.store(), room_id, channel_id, SESSION_WANT_TARGETS)
        else {
            continue;
        };
        send(queue, &want_frames(app, topic, targets));
    }
}

/// A page of `channel_id` this device reads shows `targets`: asks, by
/// summary, up to [`WANT_PEERS`] session peers reading it -- other accounts
/// before its own other devices, which tend to miss what it missed -- of
/// each message not asked for within [`WANT_INTERVAL`].
pub(super) fn want(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    targets: &[RoomOperationId],
) {
    let Ok(topic) = index::channel_topic(room_id, channel_id) else {
        return;
    };
    let mut queues = app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, None, None);
    if queues.is_empty() {
        return;
    }
    if let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) {
        others_first(&mut queues, local);
    }
    let now = Instant::now();
    let asked: Vec<RoomOperationId> = {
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
    let frames = want_frames(app, topic, asked);
    for (_, queue) in queues.into_iter().take(WANT_PEERS) {
        send(&queue, &frames);
    }
}

/// Orders a read's sessions so peers of other accounts come before the
/// local account's own other devices, newest first within each.
fn others_first<T>(queues: &mut [(AccountId, T)], local: AccountId) {
    queues.sort_by_key(|(peer, _)| *peer == local);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reads_want_asks_other_accounts_before_its_own_devices() {
        let local = AccountId::from_bytes([1; 32]);
        let other = AccountId::from_bytes([2; 32]);
        let mut queues = vec![(local, 0), (other, 1), (local, 2), (other, 3)];
        others_first(&mut queues, local);
        assert_eq!(queues, vec![(other, 1), (other, 3), (local, 0), (local, 2)]);
    }
}
