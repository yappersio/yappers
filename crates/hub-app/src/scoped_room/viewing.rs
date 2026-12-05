//! P-PRESENCE-SCALE D2 and section 5: what this device has on screen, the
//! channel each session's peer views, and the viewers of a channel this
//! device learns of. Everything here is ephemeral: it lives in this app's
//! memory ([`ScopedViewing`], held by the registry), and nothing of it is
//! stored or forwarded.
//!
//! ## On screen
//!
//! The desktop tells this device which Space it shows and which channel of
//! it is open ([`ScopedRoomUseCases::set_on_screen`]). The session runtime
//! keeps its full outbound target -- five -- in the Space on screen and
//! [`OFF_SCREEN_OUTBOUND_TARGET`] in every other joined Space
//! ([`ScopedViewing::outbound_target`]), so every Space stays live while a
//! device with many of them keeps few sessions; a change of what is on
//! screen has it reconcile at once ([`ScopedViewing::subscribe_on_screen`]).
//! A device whose desktop never said what it shows -- one with no screen --
//! keeps every Space at the full target.
//!
//! ## Viewing notices
//!
//! A device tells each session peer of the Space on screen which channel it
//! views (`Viewing`, frame 43, on the Space's governance topic): as the
//! session's peer comes to read the Space topic, whenever the open channel
//! changes -- the Space left showing `None` -- and again every
//! [`VIEWING_RENEWAL_MS`] on the session's anti-entropy round while it stays
//! open. A notice is unsigned and never forwarded: it speaks for the
//! session's own peer alone, and a receiver forgets it
//! [`VIEWING_EXPIRY_MS`] after it came unless a newer one replaced it. The
//! session's end forgets it too.
//!
//! Typing (`super::typing`) goes only to the sessions whose peer views the
//! signal's channel and may read it: a device that views nothing in a Space
//! receives no typing from it.
//!
//! ## Viewer cover
//!
//! A device viewing a channel keeps two sessions with other viewers of it,
//! as the private-channel cover keeps two with fellow readers. It asks the
//! Space's sessions once, as the channel opens, which accounts they know to
//! view it (`ViewersQuery`, frame 44, answered with `Viewers`, frame 45, at
//! most [`ROOM_SCOPED_SESSION_VIEWERS`] accounts from the answerer's own
//! notices), and the session runtime dials those it holds no session with
//! while fewer than [`VIEWER_COVER`] of its sessions view the channel
//! ([`ScopedViewing::cover_dials`]).
//!
//! ## Mirror consent
//!
//! The desktop hands over the Spaces this device's user chose to mirror
//! ([`ScopedRoomUseCases::set_mirrored_spaces`]). A Space is mirrored
//! ([`ScopedRoomUseCases::is_mirrored`]) only while it is chosen AND the local
//! account may mirror it under the Space's current governance
//! (`GovernanceState::may_mirror`). A chosen Space whose governance says the
//! account may not -- a role change, a kick, a ban, leaving -- is turned off
//! here at once, through the same path as the user's own OFF, and noted as
//! revoked for the desktop, which drops its saved consent and tells the user
//! ([`ScopedRoomUseCases::take_mirror_revocations`]). Regaining the permission
//! turns nothing back on.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomScopeId},
    limits::{ROOM_SCOPED_SESSION_VIEWERS, VIEWING_EXPIRY_MS, VIEWING_RENEWAL_MS},
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedViewers},
    wire::WireVersion,
};
use tokio::sync::watch;

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    sync::{ScopedSyncError, WeakWriterQueue, WriterQueue},
    voice_presence::presence_now_ms,
};

/// P-PRESENCE-SCALE section 5 (D5): the outbound sessions a joined Space not
/// on screen keeps. Random graphs where every device keeps two outbound
/// links are connected with high probability, so every joined Space stays
/// live.
pub(super) const OFF_SCREEN_OUTBOUND_TARGET: usize = 2;
pub(super) const MIRROR_OUTBOUND_TARGET: usize = 8;
const MAX_MIRRORED_SPACES: usize = 256;

/// P-PRESENCE-SCALE D2: how many live sessions with other viewers of the
/// channel it views a device keeps -- or all of its other viewers, when it
/// knows fewer.
pub(super) const VIEWER_COVER: usize = 2;

/// Tells apart the sessions of one room in the viewing book.
static NEXT_VIEWING_SESSION: AtomicU64 = AtomicU64::new(0);

/// What this device shows: a Space, and the channel of it that is open, if
/// any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OnScreen {
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
}

/// This app's viewing book (see the module doc).
pub(super) struct ScopedViewing {
    state: Mutex<ViewingBook>,
    /// Moves at every change of what is on screen.
    on_screen_changes: watch::Sender<u64>,
    /// Moves whenever a chosen mirror is revoked.
    mirror_revocations: watch::Sender<u64>,
}

impl Default for ScopedViewing {
    fn default() -> Self {
        Self {
            state: Mutex::new(ViewingBook::default()),
            on_screen_changes: watch::channel(0).0,
            mirror_revocations: watch::channel(0).0,
        }
    }
}

#[derive(Default)]
struct ViewingBook {
    mirrored: BTreeSet<RoomId>,
    /// Spaces where the local admin turned on the Space-waker switch (#170).
    /// A mirror is a waker regardless of this set.
    wakers: BTreeSet<RoomId>,
    mirror_settings_initialized: bool,
    mirror_settings_revision: Option<u64>,
    mirror_settings_owner: Option<(AccountId, hub_core::ids::DeviceId, u32)>,
    /// The chosen mirrors turned off because the local account may not
    /// mirror them any more, until the desktop takes them.
    mirror_revoked: BTreeSet<RoomId>,
    /// Whether the desktop ever said what it shows.
    told: bool,
    on_screen: Option<OnScreen>,
    /// Per room, each live session by its number.
    sessions: BTreeMap<RoomId, BTreeMap<u64, ViewingSession>>,
    /// The accounts a session peer told this device view the channel on
    /// screen, with when it told and which peer told (NW-31: one peer's
    /// list steers at most one dial, [`ScopedViewing::cover_dials`]).
    known: BTreeMap<AccountId, (u64, AccountId)>,
    known_recent: BTreeSet<(Reverse<u64>, AccountId)>,
}

impl ViewingBook {
    fn note_viewer(&mut self, peer: AccountId, informant: AccountId, now: u64) -> bool {
        let old = self.known.insert(peer, (now, informant)).map(|(at, _)| at);
        if let Some(old) = old {
            self.known_recent.remove(&(Reverse(old), peer));
        }
        self.known_recent.insert((Reverse(now), peer));
        while self.known.len() > 4096 {
            if let Some((_, peer)) = self.known_recent.pop_last() {
                self.known.remove(&peer);
            }
        }
        old.is_none_or(|old| now >= old.saturating_add(VIEWING_EXPIRY_MS))
    }
}

/// One session as the viewing book holds it.
struct ViewingSession {
    peer: AccountId,
    queue: WeakWriterQueue,
    readers: gossip::GossipReaders,
    /// The channel the peer views, until when its notice holds.
    viewing: Option<(RoomChannelId, u64)>,
    /// What this device last told the peer, and when.
    told: Option<(Option<RoomChannelId>, u64)>,
    /// NW-31: the channel topic this device asked the peer the viewers of
    /// (`ViewersQuery`) and has no answer to yet; a `Viewers` frame on any
    /// other topic, or a second one, is not taken.
    asked: Option<RoomScopeId>,
}

impl ViewingSession {
    /// The channel the peer views at `now_ms`, if its notice still holds.
    fn views(&self, now_ms: u64) -> Option<RoomChannelId> {
        self.viewing
            .filter(|(_, until_ms)| now_ms < *until_ms)
            .map(|(channel_id, _)| channel_id)
    }
}

impl ScopedViewing {
    fn state(&self) -> MutexGuard<'_, ViewingBook> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// P-PRESENCE-SCALE section 5: how many outbound sessions the session
    /// runtime keeps in `room_id`, `full` being its target: `full` for the
    /// Space on screen, and for every Space until the desktop first says
    /// what it shows; else at most [`OFF_SCREEN_OUTBOUND_TARGET`].
    pub(super) fn outbound_target(&self, room_id: RoomId, full: usize) -> usize {
        let book = self.state();
        if book.mirrored.contains(&room_id) {
            return MIRROR_OUTBOUND_TARGET;
        }
        let shown = book
            .on_screen
            .is_some_and(|on_screen| on_screen.room_id == room_id);
        if !book.told || shown {
            full
        } else {
            full.min(OFF_SCREEN_OUTBOUND_TARGET)
        }
    }

    /// Follows every change of what is on screen: the value moves at each.
    pub(super) fn planning_state(&self) -> (bool, Option<RoomId>) {
        let book = self.state();
        (book.told, book.on_screen.map(|shown| shown.room_id))
    }

    pub(super) fn subscribe_on_screen(&self) -> watch::Receiver<u64> {
        self.on_screen_changes.subscribe()
    }

    /// The writer queues of `room_id`'s sessions whose peer, not `except`,
    /// views `channel_id` and may read its topic `topic`.
    pub(super) fn viewer_queues(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        topic: &RoomScopeId,
        except: Option<AccountId>,
    ) -> Vec<WriterQueue> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        self.state()
            .sessions
            .get(&room_id)
            .map(|sessions| {
                sessions
                    .values()
                    .filter(|session| {
                        Some(session.peer) != except
                            && session.views(now_ms) == Some(channel_id)
                            && session.readers.reads(session.peer, topic)
                    })
                    .filter_map(|session| session.queue.upgrade())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The writer queues of `room_id`'s live sessions, each with its peer.
    pub(super) fn session_queues(&self, room_id: RoomId) -> Vec<(AccountId, WriterQueue)> {
        self.state()
            .sessions
            .get(&room_id)
            .map(|sessions| {
                sessions
                    .values()
                    .filter_map(|session| Some((session.peer, session.queue.upgrade()?)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The writer queues of `room_id`'s live sessions with `peer`.
    pub(super) fn peer_queues(&self, room_id: RoomId, peer: AccountId) -> Vec<WriterQueue> {
        self.state()
            .sessions
            .get(&room_id)
            .map(|sessions| {
                sessions
                    .values()
                    .filter(|session| session.peer == peer)
                    .filter_map(|session| session.queue.upgrade())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// P-PRESENCE-SCALE D2: whom the session runtime dials for the viewer
    /// cover of `room_id` (see the module doc): when a channel of it is on
    /// screen and fewer than [`VIEWER_COVER`] of its sessions view it, the
    /// known viewers of `candidates` -- the members it may dial now -- up to
    /// the shortfall, those not in `connected` only.
    pub(super) fn cover_dials(
        &self,
        room_id: RoomId,
        connected: &BTreeSet<AccountId>,
        candidates: &[AccountId],
    ) -> Vec<AccountId> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let book = self.state();
        let Some(OnScreen {
            channel_id: Some(channel_id),
            ..
        }) = book
            .on_screen
            .filter(|on_screen| on_screen.room_id == room_id)
        else {
            return Vec::new();
        };
        let viewing: BTreeSet<AccountId> = book
            .sessions
            .get(&room_id)
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter(|session| session.views(now_ms) == Some(channel_id))
            .map(|session| session.peer)
            .collect();
        let short = VIEWER_COVER.saturating_sub(viewing.len());
        // NW-31: a viewer this device knows of only on another peer's word; each such peer
        // steers at most one of the cover's dials.
        let mut informants = BTreeSet::new();
        candidates
            .iter()
            .copied()
            .filter(|peer| {
                !connected.contains(peer)
                    && book.known.get(peer).is_some_and(|(told_ms, informant)| {
                        now_ms < told_ms.saturating_add(VIEWING_EXPIRY_MS)
                            && informants.insert(*informant)
                    })
            })
            .take(short)
            .collect()
    }

    /// [`SessionViewing::answered`] for session `number` of `room_id`: the accounts `viewers`
    /// names, but `local`, are known to view the channel on screen when `topic` is its topic.
    /// Whether that changed what this device knows.
    /// NW-31: only the answer to a question this device asked that session ([`Self::set_on_screen`]),
    /// once; an unasked or repeated `Viewers` frame is dropped.
    fn take_answer(
        &self,
        room_id: RoomId,
        number: u64,
        topic: RoomScopeId,
        viewers: Vec<AccountId>,
        local: Option<AccountId>,
        now_ms: u64,
    ) -> bool {
        let mut book = self.state();
        let Some(session) = book
            .sessions
            .get_mut(&room_id)
            .and_then(|sessions| sessions.get_mut(&number))
            .filter(|session| session.asked == Some(topic))
        else {
            return false;
        };
        session.asked = None;
        let informant = session.peer;
        let Some(OnScreen {
            room_id: shown,
            channel_id: Some(channel_id),
        }) = book.on_screen
        else {
            return false;
        };
        let on_topic = derive_room_scope_id(&authoring::channel_scope(shown, channel_id))
            .is_ok_and(|on_screen| on_screen == topic);
        if shown != room_id || !on_topic {
            return false;
        }
        let mut changed = false;
        for viewer in viewers {
            if Some(viewer) != local && viewer != informant {
                changed |= book.note_viewer(viewer, informant, now_ms);
            }
        }
        changed
    }

    /// Direct candidates from the latest viewer hints; examined before expiry filters.
    pub(super) fn candidate_viewers(&self, room_id: RoomId, budget: usize) -> Vec<AccountId> {
        let Some(now) = presence_now_ms() else {
            return Vec::new();
        };
        let book = self.state();
        if !book
            .on_screen
            .is_some_and(|screen| screen.room_id == room_id && screen.channel_id.is_some())
        {
            return Vec::new();
        }
        book.known_recent
            .iter()
            .take(budget)
            .filter(|(at, _)| now < at.0.saturating_add(VIEWING_EXPIRY_MS))
            .map(|(_, peer)| *peer)
            .collect()
    }

    /// Sets what is on screen to `on_screen` at `now_ms`; returns the
    /// notices and questions it sends once the lock is released: `None` to
    /// every session of the Space no longer shown, the open channel to every
    /// session of the one shown, and a `ViewersQuery` for a channel newly
    /// opened. Nothing when nothing changed.
    fn set_on_screen(
        &self,
        on_screen: Option<OnScreen>,
        now_ms: u64,
    ) -> Vec<(WeakWriterQueue, RoomScopedFrame)> {
        let mut book = self.state();
        if book.told && book.on_screen == on_screen {
            return Vec::new();
        }
        book.told = true;
        let before = std::mem::replace(&mut book.on_screen, on_screen);
        book.known.clear();
        book.known_recent.clear();
        let mut frames = Vec::new();
        if let Some(before) = before
            .filter(|before| on_screen.is_none_or(|on_screen| on_screen.room_id != before.room_id))
        {
            frames.extend(tell_room(&mut book, before.room_id, None, now_ms));
        }
        if let Some(on_screen) = on_screen {
            frames.extend(tell_room(
                &mut book,
                on_screen.room_id,
                on_screen.channel_id,
                now_ms,
            ));
            let newly_open = on_screen.channel_id.filter(|channel_id| {
                before.is_none_or(|before| before.channel_id != Some(*channel_id))
            });
            if let Some(channel_id) = newly_open
                && let Ok(topic) =
                    derive_room_scope_id(&authoring::channel_scope(on_screen.room_id, channel_id))
            {
                let question = viewing_frame(RoomScopedFrameKind::ViewersQuery { topic });
                frames.extend(
                    book.sessions
                        .get_mut(&on_screen.room_id)
                        .into_iter()
                        .flat_map(BTreeMap::values_mut)
                        .filter(|session| session.readers.reads(session.peer, &topic))
                        .map(|session| {
                            session.asked = Some(topic);
                            (session.queue.clone(), question.clone())
                        }),
                );
            }
        }
        drop(book);
        self.on_screen_changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        frames
    }
}

/// The notices that tell every session of `room_id` whose peer reads the
/// Space topic that this device views `channel_id`, noted as told at
/// `now_ms`.
fn tell_room(
    book: &mut ViewingBook,
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
    now_ms: u64,
) -> Vec<(WeakWriterQueue, RoomScopedFrame)> {
    let Ok(topic) = derive_room_scope_id(&authoring::space_scope(room_id)) else {
        return Vec::new();
    };
    let frame = viewing_frame(RoomScopedFrameKind::Viewing {
        topic,
        channel: channel_id,
    });
    book.sessions
        .get_mut(&room_id)
        .into_iter()
        .flat_map(BTreeMap::values_mut)
        .filter(|session| session.readers.reads(session.peer, &topic))
        .map(|session| {
            session.told = Some((channel_id, now_ms));
            (session.queue.clone(), frame.clone())
        })
        .collect()
}

/// One session's part in the viewing book (see the module doc's "Viewing
/// notices"): registered for the session's lifetime.
pub(super) struct SessionViewing {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    /// The Space's governance topic, which notices travel on.
    topic: RoomScopeId,
    readers: gossip::GossipReaders,
    number: u64,
}

impl Drop for SessionViewing {
    fn drop(&mut self) {
        let viewing = self.app.scoped_room_runtime.viewing();
        let mut book = viewing.state();
        if let Some(sessions) = book.sessions.get_mut(&self.room_id) {
            sessions.remove(&self.number);
            if sessions.is_empty() {
                book.sessions.remove(&self.room_id);
            }
        }
    }
}

impl SessionViewing {
    /// Registers a session with `peer` in `room_id`, whose topic neighbours
    /// `gossip` knows and which writes to `queue`.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        gossip: &gossip::SessionGossip,
        queue: &WriterQueue,
    ) -> Result<Self, ScopedSyncError> {
        let topic = derive_room_scope_id(&authoring::space_scope(room_id))?;
        let number = NEXT_VIEWING_SESSION.fetch_add(1, Ordering::Relaxed);
        let readers = gossip.readers();
        app.scoped_room_runtime
            .viewing()
            .state()
            .sessions
            .entry(room_id)
            .or_default()
            .insert(
                number,
                ViewingSession {
                    peer,
                    queue: queue.downgrade(),
                    readers: readers.clone(),
                    viewing: None,
                    told: None,
                    asked: None,
                },
            );
        Ok(Self {
            app: Arc::clone(app),
            room_id,
            peer,
            topic,
            readers,
            number,
        })
    }

    /// Tells the peer the channel this device views, when its Space is on
    /// screen with a channel open and the peer reads the Space topic, unless
    /// it was told so less than [`VIEWING_RENEWAL_MS`] ago: as the session
    /// starts, as the peer comes to read the topic, and on every
    /// anti-entropy round, which renews the notice.
    pub(super) fn tell(&self, queue: &WriterQueue) {
        if !self.readers.reads(self.peer, &self.topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let viewing = self.app.scoped_room_runtime.viewing();
        let channel_id = {
            let mut book = viewing.state();
            let Some(channel_id) = book
                .on_screen
                .filter(|on_screen| on_screen.room_id == self.room_id)
                .and_then(|on_screen| on_screen.channel_id)
            else {
                return;
            };
            let Some(session) = book
                .sessions
                .get_mut(&self.room_id)
                .and_then(|sessions| sessions.get_mut(&self.number))
            else {
                return;
            };
            let fresh = session.told.is_some_and(|(told, at_ms)| {
                told == Some(channel_id) && now_ms < at_ms.saturating_add(VIEWING_RENEWAL_MS)
            });
            if fresh {
                return;
            }
            session.told = Some((Some(channel_id), now_ms));
            channel_id
        };
        let frame = viewing_frame(RoomScopedFrameKind::Viewing {
            topic: self.topic,
            channel: Some(channel_id),
        });
        if let Err(error) = queue.enqueue_live(frame) {
            tracing::debug!(?error, "scoped viewing: a notice did not encode");
        }
    }

    /// Takes the peer's `Viewing` notice on `topic`: nothing when `topic` is
    /// not the Space's or the peer may not read it.
    pub(super) fn received(&self, topic: RoomScopeId, channel_id: Option<RoomChannelId>) {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let viewing = self.app.scoped_room_runtime.viewing();
        let mut book = viewing.state();
        let mut changed = false;
        if let Some(session) = book
            .sessions
            .get_mut(&self.room_id)
            .and_then(|sessions| sessions.get_mut(&self.number))
        {
            changed = session.views(now_ms) != channel_id;
            session.viewing =
                channel_id.map(|channel_id| (channel_id, now_ms.saturating_add(VIEWING_EXPIRY_MS)));
        }
        drop(book);
        if changed {
            self.app
                .scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(self.room_id));
        }
    }

    /// Answers the peer's `ViewersQuery` on `topic`, a channel topic of the
    /// Space the peer may read, with the other accounts this device's
    /// sessions know to view that channel, at most
    /// [`ROOM_SCOPED_SESSION_VIEWERS`].
    pub(super) fn queried(
        &self,
        topic: RoomScopeId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        let Some(channel_id) = channel_of(&self.app, self.room_id, &topic) else {
            return Ok(());
        };
        let viewers: BTreeSet<AccountId> = {
            let viewing = self.app.scoped_room_runtime.viewing();
            let book = viewing.state();
            book.sessions
                .get(&self.room_id)
                .into_iter()
                .flat_map(BTreeMap::values)
                .filter(|session| {
                    session.peer != self.peer && session.views(now_ms) == Some(channel_id)
                })
                .map(|session| session.peer)
                .collect()
        };
        let viewers = RoomScopedViewers::new(
            viewers
                .into_iter()
                .take(ROOM_SCOPED_SESSION_VIEWERS)
                .collect(),
        )
        .map_err(|_| ScopedSyncError::Protocol("viewer answer exceeded its bound"))?;
        queue.enqueue_live(viewing_frame(RoomScopedFrameKind::Viewers {
            topic,
            viewers,
        }))?;
        Ok(())
    }

    /// Takes the peer's `Viewers` answer on `topic`: the accounts it names
    /// are known to view the channel when that is the channel on screen.
    pub(super) fn answered(&self, topic: RoomScopeId, viewers: Vec<AccountId>) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let local = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())
            .ok();
        let changed = self.app.scoped_room_runtime.viewing().take_answer(
            self.room_id,
            self.number,
            topic,
            viewers,
            local,
            now_ms,
        );
        if changed {
            self.app
                .scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(self.room_id));
        }
    }
}

impl ScopedRoomUseCases {
    /// Device-local consent: neither membership, key access nor governance
    /// reads this set. Native preferences bound it to 256; invalid or extra
    /// entries fail closed here too. A Space the local account may not mirror
    /// is left out and noted as revoked (see the module doc's "Mirror
    /// consent"); one whose standing cannot be read now stays chosen, and
    /// [`Self::is_mirrored`] reads it off until it can.
    pub fn set_mirrored_spaces(&self, rooms: BTreeSet<RoomId>) {
        let (rooms, revoked): (BTreeSet<_>, BTreeSet<_>) = rooms
            .into_iter()
            .filter(|room| *room.as_bytes() != [0; 32])
            .take(MAX_MIRRORED_SPACES)
            .partition(|room| self.may_mirror(*room).ok() != Some(false));
        self.update_mirrored_spaces(|_| rooms);
        self.note_mirror_revocations(revoked);
    }

    /// Replaces the chosen set with what `next` makes of it, under the book's
    /// lock, and has every reader follow: the cached mirror runtime, this
    /// device's presence hint and the session priorities of each Space whose
    /// choice changed. The user's OFF and a revocation share it.
    fn update_mirrored_spaces(&self, next: impl FnOnce(&BTreeSet<RoomId>) -> BTreeSet<RoomId>) {
        let settings_owner = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| {
                (
                    identity.account_id(),
                    identity.device_id(),
                    identity.device_generation(),
                )
            });
        let changed = {
            let mut book = self.app.scoped_room_runtime.viewing().state();
            let rooms = next(&book.mirrored);
            let changed: Vec<_> = book
                .mirrored
                .symmetric_difference(&rooms)
                .copied()
                .collect();
            book.mirrored = rooms;
            book.mirror_settings_revision = if !book.mirror_settings_initialized {
                Some(1)
            } else {
                book.mirror_settings_revision.and_then(|n| n.checked_add(1))
            };
            book.mirror_settings_initialized = true;
            book.mirror_settings_owner = settings_owner;
            changed
        };
        if let Some((owner, revision, rooms)) = self.mirror_settings_snapshot() {
            self.app
                .scoped_room_runtime
                .cached_mirrors()
                .configure(owner, revision, rooms);
        } else {
            self.app.scoped_room_runtime.cached_mirrors().disable();
        }
        for room in changed {
            super::space_presence::mirror_changed(&self.app, room, self.is_mirrored(room));
            // Yapps lane 2: a mirror turned off keeps no app room it never opened.
            if let Err(error) =
                super::app_room_unmirror::drop_unopened_app_room_objects(&self.app, room)
            {
                tracing::debug!(room = ?room, ?error, "mirror off: unopened app rooms were not dropped");
            }
            // A mirror backfills to each chain's start: its pass starts or
            // stops at once, from the durable cursors.
            let history = self.app.scoped_room_runtime.history_backfill();
            history.cancel(room);
            self.app
                .scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Priority(room));
        }
    }

    /// Notes `rooms` as revoked mirrors for the desktop and wakes its watch.
    fn note_mirror_revocations(&self, rooms: BTreeSet<RoomId>) {
        if rooms.is_empty() {
            return;
        }
        let viewing = self.app.scoped_room_runtime.viewing();
        {
            let mut book = viewing.state();
            book.mirror_revoked.extend(rooms);
            while book.mirror_revoked.len() > MAX_MIRRORED_SPACES {
                book.mirror_revoked.pop_first();
            }
        }
        viewing
            .mirror_revocations
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// Whether the local account may mirror `room` now: the owner, or a
    /// current member holding MANAGE_SPACE or MIRROR_SPACE
    /// (`GovernanceState::may_mirror`). The desktop asks it before it saves a
    /// Space's mirror consent.
    pub fn may_mirror(&self, room: RoomId) -> Result<bool, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        Ok(governance::state(&self.app, room)?.may_mirror(account_id))
    }

    /// Device-local consent for the Space-waker switch (#170): the same
    /// standing check as the mirror, since the two are the same trust
    /// decision. Spaces the account may not wake in are dropped.
    pub fn set_waker_spaces(&self, rooms: BTreeSet<RoomId>) {
        let rooms: BTreeSet<_> = rooms
            .into_iter()
            .filter(|room| *room.as_bytes() != [0; 32])
            .take(MAX_MIRRORED_SPACES)
            .filter(|room| self.may_mirror(*room).ok() != Some(false))
            .collect();
        let changed = {
            let mut book = self.app.scoped_room_runtime.viewing().state();
            let changed: Vec<_> = book.wakers.symmetric_difference(&rooms).copied().collect();
            book.wakers = rooms;
            changed
        };
        for room in changed {
            super::space_presence::waker_changed(&self.app, room, self.is_waker(room));
        }
        self.app.sibling_wake.space_wake_changed.notify_waiters();
    }

    /// The Spaces with the waker switch saved, ascending.
    pub fn waker_spaces(&self) -> BTreeSet<RoomId> {
        self.app
            .scoped_room_runtime
            .viewing()
            .state()
            .wakers
            .clone()
    }

    /// Whether this device may wake sleeping members of `room` now: its
    /// mirror is on, or its own switch is on, and the local account still
    /// passes the mirror standing check.
    pub fn is_waker(&self, room: RoomId) -> bool {
        let book = self.app.scoped_room_runtime.viewing().state();
        (book.mirrored.contains(&room) || book.wakers.contains(&room))
            && self.may_mirror(room).unwrap_or(false)
    }

    /// Follows mirror revocations: the value moves at each, and a receiver
    /// made after one still sees it as changed. What was revoked is what
    /// [`Self::take_mirror_revocations`] returns.
    #[must_use]
    pub fn subscribe_mirror_revocations(&self) -> watch::Receiver<u64> {
        self.app
            .scoped_room_runtime
            .viewing()
            .mirror_revocations
            .subscribe()
    }

    /// The chosen mirrors turned off since the last call because the local
    /// account may not mirror them any more (see the module doc's "Mirror
    /// consent"), each once.
    pub fn take_mirror_revocations(&self) -> BTreeSet<RoomId> {
        std::mem::take(
            &mut self
                .app
                .scoped_room_runtime
                .viewing()
                .state()
                .mirror_revoked,
        )
    }

    #[expect(
        clippy::type_complexity,
        reason = "A viewing epoch returns its current identity, generation and selected room set together."
    )]
    pub(super) fn mirror_settings_snapshot(
        &self,
    ) -> Option<(
        (AccountId, hub_core::ids::DeviceId, u32),
        u64,
        BTreeSet<RoomId>,
    )> {
        let book = self.app.scoped_room_runtime.viewing().state();
        if !book.mirror_settings_initialized {
            return None;
        }
        Some((
            book.mirror_settings_owner?,
            book.mirror_settings_revision?,
            book.mirrored.clone(),
        ))
    }
    pub(super) fn mirror_settings_owner(
        &self,
    ) -> Option<(AccountId, hub_core::ids::DeviceId, u32)> {
        self.app
            .scoped_room_runtime
            .viewing()
            .state()
            .mirror_settings_owner
    }
    pub(super) fn mirror_settings_ready(&self) -> bool {
        let book = self.app.scoped_room_runtime.viewing().state();
        book.mirror_settings_initialized
            && book.mirror_settings_revision.is_some()
            && book.mirror_settings_owner.is_some()
    }
    /// THE mirror switch every mirror reader keys on: `room` is chosen and
    /// the local account may mirror it now (see the module doc's "Mirror
    /// consent"). Off while that cannot be read.
    pub fn is_mirrored(&self, room: RoomId) -> bool {
        let chosen = self
            .app
            .scoped_room_runtime
            .viewing()
            .state()
            .mirrored
            .contains(&room);
        chosen && self.may_mirror(room).unwrap_or(false)
    }
    /// Every Space [`Self::is_mirrored`] holds for.
    pub fn mirrored_spaces(&self) -> BTreeSet<RoomId> {
        let chosen = self
            .app
            .scoped_room_runtime
            .viewing()
            .state()
            .mirrored
            .clone();
        chosen
            .into_iter()
            .filter(|room| self.may_mirror(*room).unwrap_or(false))
            .collect()
    }
    /// P-PRESENCE-SCALE section 5 and D2: what the desktop shows now -- the
    /// Space `room_id` with `channel_id` open, or nothing (see `viewing`'s
    /// module doc). The Space on screen keeps five outbound sessions and
    /// every other joined Space two, the session runtime reconciling at
    /// once; the Space's sessions are told the open channel, the Space no
    /// longer shown is told none, and a channel newly opened asks the
    /// Space's sessions for its viewers.
    pub fn set_on_screen(
        &self,
        room_id: Option<RoomId>,
        channel_id: Option<RoomChannelId>,
    ) -> Result<(), ScopedRoomError> {
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let on_screen = room_id.map(|room_id| OnScreen {
            room_id,
            channel_id,
        });
        let (told, before) = self.app.scoped_room_runtime.viewing().planning_state();
        if !told || before != room_id {
            tracing::info!(
                ?before,
                after = ?room_id,
                "scoped viewing: the Space on screen changed"
            );
        }
        let frames = self
            .app
            .scoped_room_runtime
            .viewing()
            .set_on_screen(on_screen, now_ms);
        self.app.scoped_room_runtime.runtime_events().publish(
            super::registry::ScopedRuntimeEvent::Viewing {
                before,
                after: room_id,
                first_told: !told,
            },
        );
        for (queue, frame) in frames {
            if let Some(queue) = queue.upgrade()
                && let Err(error) = queue.enqueue_live(frame)
            {
                tracing::debug!(?error, "scoped viewing: a frame did not encode");
            }
        }
        let backfill = self.app.scoped_room_runtime.history_backfill();
        if let Some(before) = before {
            backfill.show(before, None)?;
        }
        if let Some(room_id) = room_id {
            backfill.show(room_id, channel_id)?;
        }
        Ok(())
    }
}

/// The channel of `room_id` whose authority topic `topic` is, by the
/// Space's state; none when no channel of it has that topic.
pub(super) fn channel_of(
    app: &Arc<HubApp>,
    room_id: RoomId,
    topic: &RoomScopeId,
) -> Option<RoomChannelId> {
    let state = super::governance::state(app, room_id).ok()?;
    state
        .channels()
        .map(|(channel_id, _)| channel_id)
        .find(|channel_id| {
            derive_room_scope_id(&authoring::channel_scope(room_id, *channel_id))
                .is_ok_and(|channel_topic| channel_topic == *topic)
        })
}

fn viewing_frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// After a governance change landed in `room_id`: a chosen mirror the local
/// account may no longer mirror there is turned off through the same path as
/// the user's own OFF and noted as revoked (see the module doc's "Mirror
/// consent"). One book lookup for every other Space; never called under the
/// governance lock.
pub(super) fn mirror_standing_changed(app: &Arc<HubApp>, room_id: RoomId) {
    let chosen = app
        .scoped_room_runtime
        .viewing()
        .state()
        .mirrored
        .contains(&room_id);
    if !chosen {
        return;
    }
    let rooms = app.scoped_rooms();
    if rooms.may_mirror(room_id).ok() != Some(false) {
        return;
    }
    rooms.update_mirrored_spaces(|chosen| {
        let mut next = chosen.clone();
        next.remove(&room_id);
        next
    });
    rooms.note_mirror_revocations(BTreeSet::from([room_id]));
}

#[cfg(test)]
mod viewer_hint_tests {
    use super::*;

    fn account(marker: u8) -> AccountId {
        AccountId::from_bytes([marker; 32])
    }

    /// Registers a session with `peer` in `room_id` whose peer reads `topic`, as
    /// [`SessionViewing::join`] does; its number.
    fn session(
        viewing: &ScopedViewing,
        room_id: RoomId,
        peer: AccountId,
        topic: RoomScopeId,
    ) -> u64 {
        let (queue, _frames) = WriterQueue::new_for_test();
        let number = NEXT_VIEWING_SESSION.fetch_add(1, Ordering::Relaxed);
        viewing.state().sessions.entry(room_id).or_default().insert(
            number,
            ViewingSession {
                peer,
                queue: queue.downgrade(),
                readers: gossip::GossipReaders::reading(peer, topic),
                viewing: None,
                told: None,
                asked: None,
            },
        );
        number
    }

    /// NW-31: one member's `Viewers` frame no session of this device asked for steers none of
    /// its dials, and an answer to a question asked steers at most one of them.
    #[tokio::test]
    async fn a_members_viewer_list_steers_at_most_one_dial_and_only_when_asked() {
        let viewing = ScopedViewing::default();
        let room_id = RoomId::from_bytes([0x31; 32]);
        let channel_id = RoomChannelId::from_bytes([0x32; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
        let now_ms = presence_now_ms().unwrap();
        let (hostile, honest) = (account(1), account(2));
        let (s1, s2, s3) = (account(0x51), account(0x52), account(0x53));
        let candidates = [account(0x41), account(0x42), s1, s2, s3];

        drop(viewing.set_on_screen(
            Some(OnScreen {
                room_id,
                channel_id: Some(channel_id),
            }),
            now_ms,
        ));
        // Joined after the channel opened: never asked.
        let unasked = session(&viewing, room_id, hostile, topic);
        viewing.take_answer(room_id, unasked, topic, vec![s1, s2], None, now_ms);
        assert_eq!(
            viewing.cover_dials(room_id, &BTreeSet::new(), &candidates),
            Vec::<AccountId>::new(),
            "an answer nobody asked for is ignored"
        );

        // Asked as the channel opens again: one answer, one dial of its naming.
        let asked = session(&viewing, room_id, honest, topic);
        let hostile_asked = session(&viewing, room_id, hostile, topic);
        drop(viewing.set_on_screen(None, now_ms));
        drop(viewing.set_on_screen(
            Some(OnScreen {
                room_id,
                channel_id: Some(channel_id),
            }),
            now_ms,
        ));
        viewing.take_answer(
            room_id,
            hostile_asked,
            topic,
            vec![s1, s2, s3],
            None,
            now_ms,
        );
        viewing.take_answer(
            room_id,
            hostile_asked,
            topic,
            vec![s1, s2, s3],
            None,
            now_ms,
        );
        let _ = asked;
        let dials = viewing.cover_dials(room_id, &BTreeSet::new(), &candidates);
        assert!(
            dials.len() <= 1,
            "one informant steers at most one dial: {dials:?}"
        );
    }
}

#[cfg(test)]
mod bounded_viewer_tests {
    use super::*;
    fn peer(index: u16) -> AccountId {
        let mut bytes = [0; 32];
        bytes[..2].copy_from_slice(&index.to_be_bytes());
        AccountId::from_bytes(bytes)
    }
    #[test]
    fn recent_viewer_index_is_bounded_and_updates_without_stale_entries() {
        let mut book = ViewingBook::default();
        for index in 0..5000 {
            book.note_viewer(peer(index), peer(0), index as u64);
        }
        assert_eq!(book.known.len(), 4096);
        assert_eq!(book.known_recent.len(), 4096);
        for now in 5000..5100 {
            book.note_viewer(peer(4999), peer(0), now);
        }
        assert_eq!(book.known_recent.len(), 4096);
        assert_eq!(book.known_recent.first().unwrap().1, peer(4999));
    }
}
