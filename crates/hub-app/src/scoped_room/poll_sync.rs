//! How poll states travel between session peers: the live debounce, bounded
//! forwards, wants by summary and bounded catch-up pages.
//!
//! - **Live**: a definition, vote or end this device authors goes after a
//!   2 s debounce to every session peer reading its channel (`PollStates`).
//!   A vote taken from a peer is forwarded to other such peers, at most
//!   [`FORWARDS_PER_WINDOW`] per [`FORWARD_WINDOW`] per (channel, voter); a
//!   vote over that is held and sent by the next forward in the room.
//! - **Wants**: a `PollStatesWant` names up to
//!   [`ROOM_SCOPED_SESSION_POLL_TARGETS`] messages, each with this device's
//!   definition digest, vote summary and end; the peer answers only what
//!   differs, one poll per frame, a page of at most
//!   [`ROOM_SCOPED_SESSION_POLL_STATES`] votes, resumed by the cursor.
//! - **Session start**: asks about the newest messages of the channels both
//!   read, so a state missed live arrives as sessions rotate.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scoped_control::RoomChannelType,
    room_scoped_poll::{RoomScopedPollEndState, RoomScopedPollVoteState},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_POLL_STATES, ROOM_SCOPED_SESSION_POLL_TARGETS, RoomScopedFrame,
        RoomScopedFrameKind, RoomScopedPollCursor, RoomScopedPollStatePage, RoomScopedPollSummary,
        RoomScopedPollTargets, RoomScopedPollVotes,
    },
    wire::WireVersion,
};

use super::{index, poll_states, poll_states::PollPage, writer::WriterQueue};
use crate::HubApp;

/// How long an authored state waits before it is sent.
pub(super) const DEBOUNCE: Duration = Duration::from_secs(2);
const FORWARDS_PER_WINDOW: usize = 10;
const FORWARD_WINDOW: Duration = Duration::from_secs(5);
const WANT_INTERVAL: Duration = Duration::from_secs(60);
const WANT_PEERS: usize = 4;
const SESSION_WANT_CHANNELS: usize = 16;
const SESSION_WANT_TARGETS: usize = 32;
const ANSWER_BURST: u64 = 512;
const ANSWER_RATE: u64 = 32;
const WANTS_KEPT: usize = 4_096;

type Key = (RoomId, RoomScopeId, RoomOperationId);
type VoteKey = (RoomId, RoomScopeId, AccountId);

#[derive(Default)]
struct Inner {
    /// Per authored (room, topic, target): the generation of the pending send.
    debounce: BTreeMap<Key, u64>,
    generation: u64,
    /// Per (room, topic, voter): when its last forwards went.
    forwards: BTreeMap<VoteKey, VecDeque<Instant>>,
    /// Per room: votes held back by the forward budget.
    held: BTreeMap<
        RoomId,
        BTreeMap<(RoomScopeId, RoomOperationId, AccountId), RoomScopedPollVoteState>,
    >,
    /// When each (room, target) was last asked for.
    wanted: BTreeMap<(RoomId, RoomOperationId), Instant>,
    /// Authored polls whose definition has not gone out yet: the next flush
    /// of the key carries it, whatever change took the send over.
    definitions_owed: BTreeSet<Key>,
}

/// The runtime's poll outbox.
#[derive(Default)]
pub(super) struct PollOutbox {
    inner: Mutex<Inner>,
}

impl PollOutbox {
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

fn page(poll: PollPage) -> Option<RoomScopedPollStatePage> {
    if poll.definition.is_none() && poll.end.is_none() && poll.votes.is_empty() {
        return None;
    }
    Some(RoomScopedPollStatePage {
        target: poll.target,
        definition: poll.definition,
        votes: RoomScopedPollVotes::new(poll.votes).ok()?,
        end: poll.end,
        next: None,
    })
}

fn send(queue: &WriterQueue, frames: &[RoomScopedFrame]) {
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame.clone()) {
            tracing::debug!(?error, "scoped polls: a frame did not encode");
        }
    }
}

/// Sends `pages` of `topic` to every session reading it but session `except`.
fn broadcast(
    app: &HubApp,
    room_id: RoomId,
    topic: RoomScopeId,
    pages: Vec<PollPage>,
    except: Option<u64>,
) {
    let frames: Vec<_> = pages
        .into_iter()
        .filter_map(|poll| {
            Some(frame(RoomScopedFrameKind::PollStates {
                topic,
                poll: page(poll)?,
            }))
        })
        .collect();
    if frames.is_empty() {
        return;
    }
    for (_, queue) in app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, None, except)
    {
        send(&queue, &frames);
    }
}

/// The local account authored a state on `target`: sent after [`DEBOUNCE`].
/// `definition` marks a new poll, whose definition goes with the next send.
pub(super) fn authored(
    app: &Arc<HubApp>,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
    definition: bool,
) {
    let key = (room_id, topic, target);
    let generation = {
        let mut inner = app.scoped_room_runtime.poll_outbox().inner();
        if definition {
            inner.definitions_owed.insert(key);
        }
        inner.generation += 1;
        let generation = inner.generation;
        inner.debounce.insert(key, generation);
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

/// Sends the local account's state of `key` unless a later change took the
/// send over.
fn flush_authored(app: &HubApp, key: Key, generation: u64) {
    let with_definition = {
        let mut inner = app.scoped_room_runtime.poll_outbox().inner();
        match inner.debounce.get(&key) {
            Some(pending) if *pending == generation => {}
            _ => return,
        }
        inner.debounce.remove(&key);
        inner.definitions_owed.remove(&key)
    };
    let (room_id, topic, target) = key;
    if let Some(poll) = authored_page(app, key, with_definition) {
        broadcast(app, room_id, topic, vec![poll_page(target, poll)], None);
    }
}

/// The page a flush of the local account's state of `key` sends, with the
/// definition when `with_definition`.
fn authored_page(app: &HubApp, key: Key, with_definition: bool) -> Option<RoomScopedPollStatePage> {
    let (_, topic, target) = key;
    let local = app.scoped_room_runtime.local_account_id(app.store()).ok()?;
    let store = app.store();
    let definition = poll_states::definition_store(store, topic, target).ok()?;
    let own = poll_states::stored_vote(store, topic, target, local).ok()?;
    let end = store
        .room_scoped_index_get(
            hub_store::RoomScopedIndexTable::PollEnds,
            &hub_store::poll_tallies_key(topic, target),
        )
        .ok()?;
    let definition = with_definition.then_some(definition).flatten();
    let end = end.and_then(|raw| {
        hub_core::codec::decode_canonical_body::<RoomScopedPollEndState>(&raw).ok()
    });
    page(PollPage {
        target,
        definition: definition.map(|definition| definition.record),
        votes: own.map(|own| own.record).into_iter().collect(),
        end,
    })
}

/// The page the pending debounced flush of `target` would send, for tests.
#[cfg(test)]
pub(super) fn pending_authored(
    app: &HubApp,
    room_id: RoomId,
    topic: RoomScopeId,
    target: RoomOperationId,
) -> Option<PollPage> {
    let key = (room_id, topic, target);
    let with_definition = {
        let inner = app.scoped_room_runtime.poll_outbox().inner();
        if !inner.debounce.contains_key(&key) {
            return None;
        }
        inner.definitions_owed.contains(&key)
    };
    authored_page(app, key, with_definition).map(|poll| poll_page(target, poll))
}

/// Rebuilds the domain page a wire page carries.
fn poll_page(target: RoomOperationId, poll: RoomScopedPollStatePage) -> PollPage {
    PollPage {
        target,
        definition: poll.definition,
        votes: poll.votes.into_inner(),
        end: poll.end,
    }
}

/// Forwards `taken`, pages a peer sent and this device accepted, within the
/// forward budget, with whatever the budget held back before and allows now.
pub(super) fn forward(app: &HubApp, room_id: RoomId, taken: Vec<PollPage>, from: Option<u64>) {
    let now = Instant::now();
    let mut by_topic: BTreeMap<RoomScopeId, BTreeMap<RoomOperationId, PollPage>> = BTreeMap::new();
    let mut retry = Vec::new();
    {
        let mut inner = app.scoped_room_runtime.poll_outbox().inner();
        let allow = |inner: &mut Inner, topic: RoomScopeId, voter: AccountId| {
            let sent = inner.forwards.entry((room_id, topic, voter)).or_default();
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
        for poll in taken {
            let Some(topic) = topic_of_vote(&poll) else {
                continue;
            };
            let mut kept = PollPage {
                target: poll.target,
                definition: poll.definition.clone(),
                votes: Vec::new(),
                end: poll.end.clone(),
            };
            for vote in poll.votes {
                let voter = vote.unsigned.voter_account_id;
                if allow(&mut inner, topic, voter) {
                    kept.votes.push(vote);
                } else {
                    inner
                        .held
                        .entry(room_id)
                        .or_default()
                        .insert((topic, poll.target, voter), vote);
                }
            }
            by_topic.entry(topic).or_default().insert(poll.target, kept);
        }
        if let Some(held) = inner.held.remove(&room_id) {
            let mut kept = BTreeMap::new();
            for ((topic, target, voter), vote) in held {
                if allow(&mut inner, topic, voter) {
                    retry.push((topic, target, vote));
                } else {
                    kept.insert((topic, target, voter), vote);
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
    for (topic, target, vote) in retry {
        let entry = by_topic
            .entry(topic)
            .or_default()
            .entry(target)
            .or_insert(PollPage {
                target,
                definition: None,
                votes: Vec::new(),
                end: None,
            });
        entry.votes.push(vote);
    }
    for (topic, pages) in by_topic {
        broadcast(app, room_id, topic, pages.into_values().collect(), from);
    }
}

fn topic_of_vote(poll: &PollPage) -> Option<RoomScopeId> {
    if let Some(definition) = &poll.definition {
        return definition.unsigned.topic().ok();
    }
    if let Some(end) = &poll.end {
        return end.unsigned.topic().ok();
    }
    poll.votes
        .first()
        .and_then(|vote| vote.unsigned.topic().ok())
}

/// What one session may still be answered, in vote states: [`ANSWER_BURST`]
/// at once, refilled at [`ANSWER_RATE`] per second.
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

pub(super) fn channel_of(
    app: &HubApp,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Option<RoomChannelId> {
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

/// The summary this device holds of `target`.
fn summary_of(app: &HubApp, topic: RoomScopeId, target: RoomOperationId) -> RoomScopedPollSummary {
    let store = app.store();
    let definition = poll_states::definition_store(store, topic, target)
        .ok()
        .flatten()
        .and_then(|definition| definition.digest().ok());
    let votes = poll_states::summary(store, topic, target).unwrap_or((0, [0; 16]));
    let ended = poll_states::definition_store(store, topic, target)
        .ok()
        .flatten()
        .zip(
            poll_states::tally_store(store, topic, target)
                .ok()
                .flatten(),
        )
        .and_then(|(definition, tally)| poll_states::effective_end(&definition.payload, &tally));
    RoomScopedPollSummary {
        target,
        definition_digest: definition,
        votes,
        ended_at_ms: ended,
    }
}

/// Answers `peer` with the poll states this device holds of `targets` in
/// `topic` whose summaries differ from the peer's, one poll per frame, a
/// bounded page each, resumed by `cursor`.
#[allow(clippy::too_many_arguments)]
pub(super) fn serve(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
    topic: RoomScopeId,
    targets: &[RoomScopedPollSummary],
    budget: &mut AnswerBudget,
    cursor: Option<RoomScopedPollCursor>,
) {
    let Some(channel_id) = channel_of(app, room_id, topic) else {
        return;
    };
    for targets in targets.chunks(ROOM_SCOPED_SESSION_POLL_TARGETS) {
        let differing: Vec<_> = targets
            .iter()
            .filter_map(|theirs| {
                let ours = summary_of(app, topic, theirs.target);
                if cursor.is_some_and(|cursor| theirs.target < cursor.target)
                    || (ours.definition_digest.is_none()
                        && ours.votes.0 == 0
                        && ours.ended_at_ms.is_none())
                    || (ours.definition_digest == theirs.definition_digest
                        && ours.votes == theirs.votes
                        && ours.ended_at_ms == theirs.ended_at_ms)
                {
                    return None;
                }
                Some(*theirs)
            })
            .collect();
        for theirs in differing {
            let allowed = budget.take(ROOM_SCOPED_SESSION_POLL_STATES, tokio::time::Instant::now());
            let Ok(mut pages) = app.scoped_rooms().poll_states_for(
                room_id,
                channel_id,
                peer,
                &[theirs.target],
                (cursor, allowed.saturating_add(1)),
            ) else {
                budget.tokens += allowed as u64;
                continue;
            };
            let Some(mut poll) = pages.pop() else {
                budget.tokens += allowed as u64;
                continue;
            };
            // The peer already holds what its summary matches.
            if poll_states::definition_store(app.store(), topic, theirs.target)
                .ok()
                .flatten()
                .and_then(|definition| definition.digest().ok())
                == theirs.definition_digest
            {
                poll.definition = None;
            }
            let ours_end = poll_states::definition_store(app.store(), topic, theirs.target)
                .ok()
                .flatten()
                .zip(
                    poll_states::tally_store(app.store(), topic, theirs.target)
                        .ok()
                        .flatten(),
                )
                .and_then(|(definition, tally)| {
                    poll_states::effective_end(&definition.payload, &tally)
                });
            if ours_end == theirs.ended_at_ms {
                poll.end = None;
            }
            let next = (poll.votes.len() > allowed).then(|| {
                let looked = &poll.votes[allowed];
                RoomScopedPollCursor {
                    target: theirs.target,
                    voter: looked.unsigned.voter_account_id,
                }
            });
            poll.votes.truncate(allowed);
            budget.tokens += allowed.saturating_sub(poll.votes.len()) as u64;
            if poll.definition.is_none() && poll.end.is_none() && poll.votes.is_empty() {
                continue;
            }
            let mut wire = match page(poll) {
                Some(page) => page,
                None => continue,
            };
            wire.next = next;
            send(
                queue,
                &[frame(RoomScopedFrameKind::PollStates { topic, poll: wire })],
            );
        }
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
    targets
        .chunks(ROOM_SCOPED_SESSION_POLL_TARGETS)
        .filter_map(|chunk| {
            RoomScopedPollTargets::new(
                chunk
                    .iter()
                    .map(|target| summary_of(app, topic, *target))
                    .collect(),
            )
            .ok()
        })
        .map(|targets| {
            frame(RoomScopedFrameKind::PollStatesWant {
                topic,
                targets,
                cursor: None,
                ext: Default::default(),
            })
        })
        .collect()
}

/// A session with `peer` started, or the peer came to read `gained` topics:
/// asks it by summary about the newest messages of both-read text channels.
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

/// A page of `channel_id` this device reads shows `targets`: asks up to
/// [`WANT_PEERS`] session peers, each target at most once per
/// [`WANT_INTERVAL`].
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
        let mut inner = app.scoped_room_runtime.poll_outbox().inner();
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

fn others_first<T>(queues: &mut [(AccountId, T)], local: AccountId) {
    queues.sort_by_key(|(peer, _)| *peer == local);
}

/// One `PollStates` domain page from its wire form.
pub(super) fn from_wire(page: RoomScopedPollStatePage) -> PollPage {
    PollPage {
        target: page.target,
        definition: page.definition,
        votes: page.votes.into_inner(),
        end: page.end,
    }
}
