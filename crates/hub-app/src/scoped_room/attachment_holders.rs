//! P-ATTACHMENT-SWARM: who holds which attachment. A device that completed
//! an attachment's download, and will serve it, tells the peers of every
//! session of the Space that read the attachment's channel: `ObjectHave`,
//! frame 48, on the channel's topic, naming up to
//! [`ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS`] content ids. The first one is
//! told at once, so the members waiting for a neighbour's copy of a fresh file
//! find it before they ask its uploader; the downloads that complete in the
//! [`OBJECT_HAVE_BATCH_MS`] after a notice go out together as the next one.
//!
//! A receiver keeps, per session, the content ids its peer announced, for
//! [`OBJECT_HAVE_EXPIRY_MS`] and at most [`HELD_PER_SESSION`] of them; the
//! session's end forgets them. Only a notice from a peer that reads the
//! channel, on one of the Space's channels, counts. A fetch asks the peers
//! that announced the attachment first
//! ([`ScopedRoomUseCases::announced_attachment_holders`]). A notice is a
//! hint, never a grant: the permit request still decides whether the peer
//! serves, under its own settings. A notice also wakes a download of the
//! same file that waits for a holder (`super::attachment_retries`).
//! Everything here is ephemeral: it lives in this app's memory
//! ([`ScopedAttachmentHolders`], held by the registry), and nothing of it is
//! stored or forwarded.
//!
//! Soundboard (2026-11-18 design, 2.4): Space sound clips are announced the
//! same way in `SoundHave`, frame 69, on the Space's own topic: as a session
//! starts this device tells a member peer the sounds whose clips it holds
//! ([`SessionHolders::tell_sounds`]), and it tells its sessions' member peers
//! of a clip it gains ([`ScopedRoomUseCases::announce_space_sound_held`]), up
//! to [`ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS`] sounds a notice. A received
//! entry counts only when its content id is the one its live sound's clip
//! derives, and is kept in the same book, by content id, so a sound fetch
//! asks its announcers first.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{AccountId, ContentId, RoomChannelId, RoomId, RoomScopeId},
    limits::{ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS, ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS},
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedObjectHaves, RoomScopedSoundHaveEntry,
        RoomScopedSoundHaves,
    },
    wire::WireVersion,
};

use crate::HubApp;

use super::{
    ScopedRoomUseCases, authoring, gossip, governance, space_sounds,
    sync::{WeakWriterQueue, WriterQueue},
    viewing::channel_of,
    voice_presence::presence_now_ms,
};

/// How long after a notice completed downloads gather for the next one.
pub(super) const OBJECT_HAVE_BATCH_MS: u64 = 1_000;
/// How long a receiver keeps an announced holder.
pub(super) const OBJECT_HAVE_EXPIRY_MS: u64 = 5 * 60_000;
/// The most announced content ids kept per session; a further one replaces
/// the one that expires first.
const HELD_PER_SESSION: usize = 512;

/// Numbers every registered session.
static NEXT_HOLDER_SESSION: AtomicU64 = AtomicU64::new(1);

/// This app's holder book (see the module doc).
#[derive(Default)]
pub(super) struct ScopedAttachmentHolders {
    state: Mutex<HolderBook>,
}

#[derive(Default)]
struct HolderBook {
    /// Per room, each live session by its number.
    sessions: BTreeMap<RoomId, BTreeMap<u64, HolderSession>>,
    announced: Announcements,
    /// Per room and channel topic, the content ids this device's next notice
    /// names.
    outgoing: BTreeMap<(RoomId, RoomScopeId), BTreeSet<ContentId>>,
    /// A notice left less than [`OBJECT_HAVE_BATCH_MS`] ago: a task sends the
    /// next one when that time is over.
    batching: bool,
}

/// One session as the holder book holds it, for sending.
struct HolderSession {
    peer: AccountId,
    queue: WeakWriterQueue,
    readers: gossip::GossipReaders,
}

/// What each session's peer announced it holds, and until when.
#[derive(Default)]
struct Announcements {
    sessions: BTreeMap<RoomId, BTreeMap<u64, Announced>>,
}

struct Announced {
    peer: AccountId,
    held: BTreeMap<ContentId, u64>,
}

impl Announcements {
    /// `peer`'s session `number` in `room_id` announced `objects` at
    /// `now_ms`; the ones it did not already hold announced, which are news.
    fn record(
        &mut self,
        room_id: RoomId,
        number: u64,
        peer: AccountId,
        objects: &[ContentId],
        now_ms: u64,
    ) -> Vec<ContentId> {
        let announced = self
            .sessions
            .entry(room_id)
            .or_default()
            .entry(number)
            .or_insert_with(|| Announced {
                peer,
                held: BTreeMap::new(),
            });
        announced.held.retain(|_, until_ms| now_ms < *until_ms);
        let until_ms = now_ms.saturating_add(OBJECT_HAVE_EXPIRY_MS);
        let mut news = Vec::new();
        for object in objects {
            if announced.held.len() >= HELD_PER_SESSION && !announced.held.contains_key(object) {
                let first = announced
                    .held
                    .iter()
                    .min_by_key(|(_, until_ms)| **until_ms)
                    .map(|(object, _)| *object);
                if let Some(first) = first {
                    announced.held.remove(&first);
                }
            }
            if announced.held.insert(*object, until_ms).is_none() {
                news.push(*object);
            }
        }
        news
    }

    /// Session `number` of `room_id` ended.
    fn forget(&mut self, room_id: RoomId, number: u64) {
        if let Some(sessions) = self.sessions.get_mut(&room_id) {
            sessions.remove(&number);
            if sessions.is_empty() {
                self.sessions.remove(&room_id);
            }
        }
    }

    /// The peers whose announcement of `content_id` in `room_id` still holds
    /// at `now_ms`.
    fn holders(&self, room_id: RoomId, content_id: ContentId, now_ms: u64) -> BTreeSet<AccountId> {
        self.sessions
            .get(&room_id)
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter(|announced| {
                announced
                    .held
                    .get(&content_id)
                    .is_some_and(|until_ms| now_ms < *until_ms)
            })
            .map(|announced| announced.peer)
            .collect()
    }
}

impl ScopedAttachmentHolders {
    fn state(&self) -> MutexGuard<'_, HolderBook> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends every waiting notice: to each session of its room whose peer
    /// reads its channel. With none waiting it ends the batch and answers
    /// `false`.
    fn flush(&self) -> bool {
        let sends: Vec<(WriterQueue, RoomScopedFrame)> = {
            let mut book = self.state();
            if book.outgoing.is_empty() {
                book.batching = false;
                return false;
            }
            let outgoing = std::mem::take(&mut book.outgoing);
            let mut sends = Vec::new();
            for ((room_id, topic), objects) in outgoing {
                let objects: Vec<ContentId> = objects.into_iter().collect();
                let Some(sessions) = book.sessions.get(&room_id) else {
                    continue;
                };
                for chunk in objects.chunks(ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS) {
                    let Ok(objects) = RoomScopedObjectHaves::new(chunk.to_vec()) else {
                        continue;
                    };
                    let frame = RoomScopedFrame {
                        version: WireVersion::new(),
                        kind: RoomScopedFrameKind::ObjectHave { topic, objects },
                    };
                    for session in sessions.values() {
                        if session.readers.reads(session.peer, &topic)
                            && let Some(queue) = session.queue.upgrade()
                        {
                            sends.push((queue, frame.clone()));
                        }
                    }
                }
            }
            sends
        };
        for (queue, frame) in sends {
            if let Err(error) = queue.enqueue_live(frame) {
                tracing::debug!(?error, "scoped object have: a notice did not encode");
            }
        }
        true
    }
}

/// A session's part in the holder book: registered for the session's
/// lifetime.
pub(super) struct SessionHolders {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    readers: gossip::GossipReaders,
    number: u64,
}

impl Drop for SessionHolders {
    fn drop(&mut self) {
        let mut book = self.app.scoped_room_runtime.attachment_holders().state();
        if let Some(sessions) = book.sessions.get_mut(&self.room_id) {
            sessions.remove(&self.number);
            if sessions.is_empty() {
                book.sessions.remove(&self.room_id);
            }
        }
        book.announced.forget(self.room_id, self.number);
    }
}

impl SessionHolders {
    /// Registers a session with `peer` in `room_id`, whose topic neighbours
    /// `gossip` knows and which writes to `queue`.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        gossip: &gossip::SessionGossip,
        queue: &WriterQueue,
    ) -> Self {
        let number = NEXT_HOLDER_SESSION.fetch_add(1, Ordering::Relaxed);
        let readers = gossip.readers();
        app.scoped_room_runtime
            .attachment_holders()
            .state()
            .sessions
            .entry(room_id)
            .or_default()
            .insert(
                number,
                HolderSession {
                    peer,
                    queue: queue.downgrade(),
                    readers: readers.clone(),
                },
            );
        Self {
            app: Arc::clone(app),
            room_id,
            peer,
            readers,
            number,
        }
    }

    /// Test support: a session with `peer` in `room_id`, whose topic
    /// neighbours are `readers`, that the holder book never sends to.
    #[cfg(test)]
    pub(super) fn for_test(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        readers: gossip::GossipReaders,
    ) -> Self {
        Self {
            app: Arc::clone(app),
            room_id,
            peer,
            readers,
            number: NEXT_HOLDER_SESSION.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Takes the peer's `ObjectHave` naming `objects` on `topic` (see the
    /// module doc): kept when the peer reads `topic` and it is one of the
    /// Space's channels, and a download waiting for a holder of one this
    /// session did not already announce is due at once. A repeated notice only
    /// renews its announcement (M20): it never makes a retry skip its backoff.
    pub(super) fn received(&self, topic: RoomScopeId, objects: Vec<ContentId>) {
        if !self.readers.reads(self.peer, &topic)
            || channel_of(&self.app, self.room_id, &topic).is_none()
        {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let news = self
            .app
            .scoped_room_runtime
            .attachment_holders()
            .state()
            .announced
            .record(self.room_id, self.number, self.peer, &objects, now_ms);
        if news.is_empty() {
            return;
        }
        let room_id = self.room_id;
        self.app
            .scoped_room_runtime
            .attachment_retries()
            .wake_where(tokio::time::Instant::now(), |request| {
                request.space().is_some_and(|file| file.room_id == room_id)
                    && news.contains(&request.content_id)
            });
        // A mirror here fetches the files it waits for from the peer that holds some.
        self.app
            .scoped_room_runtime
            .cached_mirrors()
            .holder_back(room_id);
    }

    /// Soundboard: tells the peer, as the session starts, the Space sounds
    /// whose clips this device holds (see the module doc); a peer that is not
    /// a member hears nothing. Best effort.
    pub(super) fn tell_sounds(&self, queue: &WriterQueue) {
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return;
        };
        if !state.is_member(self.peer) {
            return;
        }
        let entries = match self
            .app
            .scoped_rooms()
            .held_space_sound_entries(self.room_id, &state)
        {
            Ok(entries) => entries,
            Err(error) => {
                tracing::debug!(?error, "scoped sound have: the held sounds were not read");
                return;
            }
        };
        for frame in sound_have_frames(self.room_id, &entries) {
            if let Err(error) = queue.enqueue_live(frame) {
                tracing::debug!(?error, "scoped sound have: a notice did not encode");
            }
        }
    }

    /// Soundboard: takes the peer's `SoundHave` naming `sounds` on `topic`
    /// (see the module doc): kept when `topic` is the Space's own and the
    /// peer is a member, for the entries that name a live sound's clip.
    pub(super) fn received_sounds(
        &self,
        topic: RoomScopeId,
        sounds: Vec<RoomScopedSoundHaveEntry>,
    ) {
        if Some(topic) != space_topic(self.room_id) {
            return;
        }
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return;
        };
        if !state.is_member(self.peer) {
            return;
        }
        let objects =
            space_sounds::announced_space_sound_content_ids(self.room_id, &state, &sounds);
        if objects.is_empty() {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        self.app
            .scoped_room_runtime
            .attachment_holders()
            .state()
            .announced
            .record(self.room_id, self.number, self.peer, &objects, now_ms);
    }
}

/// `room_id`'s Space governance topic, which `SoundHave` names.
fn space_topic(room_id: RoomId) -> Option<RoomScopeId> {
    derive_room_scope_id(&authoring::space_scope(room_id)).ok()
}

/// `entries`, ascending by sound id, as `SoundHave` notices on `room_id`'s
/// Space topic of at most [`ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS`] each.
fn sound_have_frames(
    room_id: RoomId,
    entries: &[RoomScopedSoundHaveEntry],
) -> Vec<RoomScopedFrame> {
    let Some(topic) = space_topic(room_id) else {
        return Vec::new();
    };
    entries
        .chunks(ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS)
        .filter_map(|chunk| RoomScopedSoundHaves::new(chunk.to_vec()).ok())
        .map(|sounds| RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::SoundHave { topic, sounds },
        })
        .collect()
}

impl ScopedRoomUseCases {
    /// P-ATTACHMENT-SWARM: this device now holds, and serves, the
    /// attachment `content_id` of `channel_id` in `room_id`; the peers of
    /// the Space's sessions that read the channel hear of it at once, or in
    /// the next batch when a notice just left (see `attachment_holders`'
    /// module doc). Best effort.
    pub(crate) fn announce_attachment_held(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        content_id: ContentId,
    ) {
        let Ok(topic) = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)) else {
            return;
        };
        let holders = self.app.scoped_room_runtime.attachment_holders();
        {
            let mut book = holders.state();
            book.outgoing
                .entry((room_id, topic))
                .or_default()
                .insert(content_id);
            if std::mem::replace(&mut book.batching, true) {
                return;
            }
        }
        holders.flush();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            holders.state().batching = false;
            return;
        };
        let app = Arc::clone(&self.app);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(OBJECT_HAVE_BATCH_MS)).await;
                if !app.scoped_room_runtime.attachment_holders().flush() {
                    return;
                }
            }
        });
    }

    /// P-ATTACHMENT-SWARM: the accounts whose session peers announced, and
    /// still hold by their notice, the attachment `content_id` in `room_id`.
    pub(crate) fn announced_attachment_holders(
        &self,
        room_id: RoomId,
        content_id: ContentId,
    ) -> BTreeSet<AccountId> {
        let Some(now_ms) = presence_now_ms() else {
            return BTreeSet::new();
        };
        self.app
            .scoped_room_runtime
            .attachment_holders()
            .state()
            .announced
            .holders(room_id, content_id, now_ms)
    }

    /// Soundboard: this device now holds, and serves, the clip `entry`
    /// names; each live session of `room_id` whose peer is a member hears of
    /// it at once (see the module doc). Best effort.
    pub(super) fn announce_space_sound_held(
        &self,
        room_id: RoomId,
        entry: RoomScopedSoundHaveEntry,
    ) {
        let Ok(state) = governance::state(&self.app, room_id) else {
            return;
        };
        let frames = sound_have_frames(room_id, std::slice::from_ref(&entry));
        let queues: Vec<WriterQueue> = {
            let book = self.app.scoped_room_runtime.attachment_holders().state();
            book.sessions
                .get(&room_id)
                .into_iter()
                .flat_map(BTreeMap::values)
                .filter(|session| state.is_member(session.peer))
                .filter_map(|session| session.queue.upgrade())
                .collect()
        };
        for queue in queues {
            for frame in &frames {
                if let Err(error) = queue.enqueue_live(frame.clone()) {
                    tracing::debug!(?error, "scoped sound have: a notice did not encode");
                }
            }
        }
    }

    /// The number of members the Space's governance names, 0 when it cannot be read.
    pub(crate) fn space_member_count(&self, room_id: RoomId) -> usize {
        super::governance::state(&self.app, room_id)
            .map(|governance| governance.member_count())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> RoomId {
        RoomId::from_bytes([1; 32])
    }

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn content(byte: u8) -> ContentId {
        ContentId::from_bytes([byte; 32])
    }

    /// The first device to hold a fresh file says so at once; what it completes
    /// in the second after goes out as one notice, and after a quiet second the
    /// next is told at once again.
    #[tokio::test(start_paused = true)]
    async fn the_first_copy_is_announced_at_once_and_later_ones_together() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let channel_id = RoomChannelId::from_bytes([2; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room(), channel_id)).unwrap();
        let queue = WriterQueue::new();
        app.scoped_room_runtime
            .attachment_holders()
            .state()
            .sessions
            .entry(room())
            .or_default()
            .insert(
                1,
                HolderSession {
                    peer: account(3),
                    queue: queue.downgrade(),
                    readers: gossip::GossipReaders::reading(account(3), topic),
                },
            );
        let notices = || {
            queue
                .drain_queued_for_test()
                .into_iter()
                .filter(|frame| matches!(frame.kind, RoomScopedFrameKind::ObjectHave { .. }))
                .collect::<Vec<_>>()
        };
        let notice = |objects: Vec<ContentId>| RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::ObjectHave {
                topic,
                objects: RoomScopedObjectHaves::new(objects).unwrap(),
            },
        };
        let announce = |byte| {
            app.scoped_rooms()
                .announce_attachment_held(room(), channel_id, content(byte));
        };
        let pass = |millis| tokio::time::sleep(Duration::from_millis(millis));

        announce(7);
        assert_eq!(
            notices(),
            [notice(vec![content(7)])],
            "no time passed before the first notice"
        );
        announce(8);
        pass(500).await;
        announce(9);
        assert!(notices().is_empty(), "later news waits for its batch");
        pass(501).await;
        assert_eq!(notices(), [notice(vec![content(8), content(9)])]);

        // A batch that left starts the next second; a quiet one ends it.
        announce(10);
        assert!(notices().is_empty());
        pass(1_000).await;
        assert_eq!(notices(), [notice(vec![content(10)])]);
        pass(1_000).await;
        announce(11);
        assert_eq!(notices(), [notice(vec![content(11)])]);
    }

    /// A peer's announcement holds for its expiry and its session only, and
    /// a session keeps a bounded number of them.
    #[test]
    fn announcements_expire_end_with_their_session_and_stay_bounded() {
        let mut announced = Announcements::default();
        announced.record(room(), 1, account(3), &[content(7), content(8)], 1_000);
        announced.record(room(), 2, account(4), &[content(8)], 2_000);
        assert_eq!(
            announced.holders(room(), content(8), 2_000),
            BTreeSet::from([account(3), account(4)])
        );
        assert_eq!(
            announced.holders(room(), content(7), 1_000 + OBJECT_HAVE_EXPIRY_MS),
            BTreeSet::new()
        );
        assert_eq!(
            announced.holders(RoomId::from_bytes([2; 32]), content(8), 2_000),
            BTreeSet::new()
        );
        announced.forget(room(), 1);
        assert_eq!(
            announced.holders(room(), content(8), 2_000),
            BTreeSet::from([account(4)])
        );

        let numbered = |index: usize| {
            let mut id = [9; 32];
            id[..4].copy_from_slice(&u32::try_from(index).unwrap().to_le_bytes());
            ContentId::from_bytes(id)
        };
        let mut bounded = Announcements::default();
        for (now_ms, index) in (0_u64..).zip(0..=HELD_PER_SESSION) {
            bounded.record(room(), 1, account(3), &[numbered(index)], now_ms);
        }
        let held = &bounded.sessions[&room()][&1].held;
        assert_eq!(held.len(), HELD_PER_SESSION);
        // The earliest announced, which expires first, made room.
        assert!(!held.contains_key(&numbered(0)));
        assert!(held.contains_key(&numbered(HELD_PER_SESSION)));
    }
}
