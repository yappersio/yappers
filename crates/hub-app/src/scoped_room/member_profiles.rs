//! Plan slice S47b (ADR 0039): the display name each member of a Space shows
//! the others, as a redacted room member profile card
//! (`hub_core::room_member_profile_card`) its own device signed for that
//! Space. About and status stay with accepted contacts
//! (`crate::profile_publication`); a card carries the name, the friend code
//! (plan slice FF1) and, since test round 1, T9, the small profile photo.
//!
//! ## This device's card
//!
//! Signed when it is sent, never stored: the local account's current
//! profile name, photo and revision, under the manifest of the account authority
//! the Space's sessions present (`ScopedRoomUseCases::local_account_authority`),
//! by the device key the sessions run with, created at the presence clock's
//! now. An account without a profile sends none.
//!
//! ## Sessions
//!
//! Every session greets its peer once the peer reads the Space topic -- as
//! the session starts, or as soon as the peer's topics grow to it
//! (`gossip::PeerTopicsWatch`), as presence does -- with this device's card
//! and, when due, a `MemberProfilesRequest` (frame 32). A request is due
//! once per Space after the app starts, and after that only when some other
//! current member's card is missing here that was not missing at the last
//! request, or whose back-off ran out: an account that stays missing after
//! a request is not asked for again for [`MISSING_CARD_BACKOFF`], doubling
//! up to [`MISSING_CARD_BACKOFF_CAP`], on the monotonic clock (plan
//! P-SPACE-SCALE R-SPACE-10, an interim until a request can say what the
//! asker holds). A member without a profile therefore never makes every
//! session rotation fetch the whole Space's cards; a Space whose state
//! cannot be read asks nothing.
//!
//! A session answers one request, the first, with the stored
//! card of every current member but the asker, and this device's own, at
//! most [`MEMBER_PROFILES_SNAPSHOT_MAX_CARDS`], in frames of eight. A peer
//! that does not read the Space topic -- no member, or a removed one -- is
//! neither greeted nor answered, and its frames are dropped whole. A
//! greeting counts as sent only once the writer queued every frame of it,
//! an answer once it queued a card of every account; one it refused a frame
//! of goes on on the session's next anti-entropy round
//! (`SessionMemberProfiles::retry`) -- a greeting again, an answer with the
//! accounts it did not queue yet -- so a peer behind at the wrong moment does
//! not go without names for the session. Cards carry photos (up to 55,138
//! bytes each, test round 1, T9), so a large Space's answer may take more
//! than the writer's reply classes hold at once; it goes out over rounds.
//!
//! A `MemberProfiles` card (frame 31) is taken only when it names this
//! Space, is not this account's own, names a current member, verifies
//! against the exact manifest of that member's accepted authority
//! (`hub_crypto::verify_room_member_profile_card`) and carries a higher
//! profile revision than the stored one, or the same revision with another
//! friend code, issued later
//! (`hub_store::Store::put_room_scoped_member_profile`). A card taken goes
//! at once to every session of every other peer that reads the Space
//! topic, so a rename crosses the Space session by session; the Space's
//! member list is invalidated.
//!
//! A new profile of this device reaches every Space it holds a session in
//! through [`ScopedRoomUseCases::announce_member_profile`], which
//! `crate::profile_publication`'s runtime calls when the profile revision
//! moves, and the account network when the personal friend code is created
//! or rotated. Every frame travels on the repair class
//! (`sync::WriterQueue::enqueue_live`): a card the writer refuses comes again
//! with the next session's greeting.
//!
//! ## The friend code
//!
//! Plan slice FF1: this device's card carries its personal short friend
//! code when it keeps one (`crate::short_codes`), so any member can send it
//! a friend request in one click, as on Discord
//! ([`ScopedRoomUseCases::member_friend_code`]). Anyone in a shared Space
//! can therefore ask to be its friend; the code opens only the friend
//! invite it already hands out, and rotating it stops the old one.
//!
//! ## Removal
//!
//! The stored cards of accounts that are no members any more go whenever
//! the Space's presence task checks its members (`space_presence`), and
//! every card of a Space goes once the local account is no member of it any
//! more after it was one. Reads name current members only, whatever is
//! stored.
//!
//! ## Reads
//!
//! Test round 1, T9: a card with its photo is up to 55 KB, so member lists
//! never decode every card of a Space. This app keeps, per Space, what the
//! stored cards say of each account but the photo bytes
//! ([`ScopedMemberProfiles::held`]), read once and dropped whenever this
//! module, the table's only writer, changes the Space's cards; a photo is
//! one point read of its card ([`ScopedRoomUseCases::member_avatar`]). A
//! member list states each member's photo by its [`PhotoMark`] -- whether
//! the card has one, and the card's profile revision -- taken from that
//! kept summary, so a list reads no photo.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    domain::ProfileSmallAvatar,
    ids::{AccountId, RoomId, RoomScopeId},
    limits::{MEMBER_PROFILES_SNAPSHOT_MAX_CARDS, ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS},
    profile_avatar::inspect_small_avatar,
    room_member_profile_card::{
        MemberFriendCode, RoomMemberProfileCard, RoomMemberProfileCardUnsigned,
    },
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedMemberProfileCards},
    view::ProfileView,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, ShortCode, verify_room_member_profile_card};
use hub_room::GovernanceState;
use hub_store::RoomScopedMemberProfilePut;
use tokio::time::Instant;

use crate::{HubApp, StateInvalidationScope};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    sync::{ScopedSyncError, WriterQueue},
    voice_presence::presence_now_ms,
};

/// How long an account whose card stayed missing after a request is not
/// asked for again, at first (see the module doc's "Sessions").
const MISSING_CARD_BACKOFF: Duration = Duration::from_secs(6 * 60 * 60);
/// The longest [`MISSING_CARD_BACKOFF`] grows to by doubling.
const MISSING_CARD_BACKOFF_CAP: Duration = Duration::from_secs(24 * 60 * 60);

/// When an account missing at a request may be asked for again, and the
/// back-off that set it.
#[derive(Clone, Copy, Debug)]
struct MissingBackoff {
    due: Instant,
    interval: Duration,
}

impl MissingBackoff {
    fn first(now: Instant) -> Self {
        Self {
            due: now + MISSING_CARD_BACKOFF,
            interval: MISSING_CARD_BACKOFF,
        }
    }

    fn next(self, now: Instant) -> Self {
        let interval = (self.interval * 2).min(MISSING_CARD_BACKOFF_CAP);
        Self {
            due: now + interval,
            interval,
        }
    }
}

/// This app's member profile exchange (see the module doc): per Space it
/// asked a peer for cards in since it started, the accounts missing at its
/// requests with their back-off, what each Space's stored cards say, and the
/// local account's profile its cards and member lists name it by.
#[derive(Default)]
pub(super) struct ScopedMemberProfiles {
    requested: Mutex<BTreeMap<RoomId, BTreeMap<AccountId, MissingBackoff>>>,
    /// Per Space, what its stored cards say of each account (see the module
    /// doc's "Reads"): read from the store once, dropped by
    /// [`Self::forget_held`] after every write of the Space's cards.
    held: Mutex<BTreeMap<RoomId, Arc<BTreeMap<AccountId, HeldCard>>>>,
    /// The local account's profile, read from its account view once and kept
    /// until [`ScopedRoomUseCases::announce_member_profile`] -- which the
    /// profile publication runtime calls whenever the profile revision
    /// moves, a sibling device's write included -- drops it; so greetings,
    /// answers and member lists never read the account view, whose rebuild
    /// every Space handshake would otherwise force.
    local_profile: Mutex<Option<ProfileView>>,
}

impl ScopedMemberProfiles {
    /// The local account `account_id`'s profile (see
    /// [`Self::local_profile`]'s field): the kept one, else the account
    /// view's as it stands now (`HubApp::current_account_view`), kept when
    /// there is one. Readers arriving meanwhile wait for that one read.
    fn local_profile(&self, app: &HubApp, account_id: AccountId) -> Option<ProfileView> {
        let mut kept = self
            .local_profile
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() {
            *kept = match app.current_account_view(account_id) {
                Ok(checkpoint) => checkpoint.snapshot.id_body.profile,
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "scoped member profiles: the account view is unavailable"
                    );
                    None
                }
            };
        }
        kept.clone()
    }

    /// What `room_id`'s stored cards say of each account (see the module
    /// doc's "Reads"): the kept map, else the store's, kept. The lock is held
    /// through the read, so a write's [`Self::forget_held`] waits for it and
    /// never leaves an older map kept. A failed read is not kept.
    fn held(&self, app: &HubApp, room_id: RoomId) -> Arc<BTreeMap<AccountId, HeldCard>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cards) = held.get(&room_id) {
            return Arc::clone(cards);
        }
        let cards = match app.store().room_scoped_member_profiles(room_id) {
            Ok(cards) => cards,
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scoped member profiles: reading the stored cards failed"
                );
                return Arc::default();
            }
        };
        let cards: Arc<BTreeMap<AccountId, HeldCard>> = Arc::new(
            cards
                .iter()
                .map(|card| (card.unsigned.account_id, HeldCard::of(card)))
                .collect(),
        );
        held.insert(room_id, Arc::clone(&cards));
        cards
    }

    /// Drops what [`Self::held`] kept of `room_id`: its cards changed.
    fn forget_held(&self, room_id: RoomId) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&room_id);
    }

    /// Drops the kept local profile: the profile changed.
    fn forget_local_profile(&self) {
        *self
            .local_profile
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Whether a greeting in `room_id` asks for cards at `now`, `missing`
    /// being the other current members whose cards this device lacks (see
    /// the module doc's "Sessions"): the Space's first request since the app
    /// started, else only for an account newly missing or whose back-off ran
    /// out. Notes what it asks for.
    fn should_request(&self, room_id: RoomId, missing: &BTreeSet<AccountId>, now: Instant) -> bool {
        let mut requested = self
            .requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let asked = match requested.entry(room_id) {
            Entry::Vacant(vacant) => {
                vacant.insert(
                    missing
                        .iter()
                        .map(|account_id| (*account_id, MissingBackoff::first(now)))
                        .collect(),
                );
                return true;
            }
            Entry::Occupied(occupied) => occupied.into_mut(),
        };
        asked.retain(|account_id, _| missing.contains(account_id));
        let mut due = false;
        for account_id in missing {
            match asked.entry(*account_id) {
                Entry::Vacant(vacant) => {
                    vacant.insert(MissingBackoff::first(now));
                    due = true;
                }
                Entry::Occupied(mut occupied) if occupied.get().due <= now => {
                    let backoff = occupied.get().next(now);
                    occupied.insert(backoff);
                    due = true;
                }
                Entry::Occupied(_) => {}
            }
        }
        due
    }
}

/// What one stored card says of its member, but its photo's bytes (see the
/// module doc's "Reads").
#[derive(Clone, Debug)]
struct HeldCard {
    display_name: String,
    profile_revision: u64,
    has_avatar: bool,
}

impl HeldCard {
    fn of(card: &RoomMemberProfileCard) -> Self {
        Self {
            display_name: card.unsigned.display_name.as_str().to_owned(),
            profile_revision: card.unsigned.profile_revision,
            has_avatar: card.unsigned.small_avatar.is_some(),
        }
    }
}

/// One session's part in its Space's member profile exchange (see the module
/// doc's "Sessions").
pub(super) struct SessionMemberProfiles {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    /// The Space's governance topic, which cards travel on.
    topic: RoomScopeId,
    readers: gossip::GossipReaders,
    local_account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    /// Whether the session greeted its peer, every frame of it queued.
    greeted: AtomicBool,
    /// Whether the greeting carries a request: once the Space's request book
    /// granted one, a greeting the writer refused a frame of asks again.
    requesting: AtomicBool,
    /// Whether the peer asked for cards.
    asked: AtomicBool,
    /// Whether the session answered its peer's request, a card of every
    /// account queued.
    answered: AtomicBool,
    /// The accounts whose cards the answer queued so far (see the module
    /// doc's "Sessions").
    answered_accounts: Mutex<BTreeSet<AccountId>>,
}

impl SessionMemberProfiles {
    /// The part of a session with `peer` in `room_id`, whose topic
    /// neighbours `gossip` knows and which runs with `device`.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        gossip: &gossip::SessionGossip,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<Self, ScopedSyncError> {
        let local_account_id = app.scoped_room_runtime.local_account_id(app.store())?;
        let topic = derive_room_scope_id(&authoring::space_scope(room_id))?;
        Ok(Self {
            app: Arc::clone(app),
            room_id,
            peer,
            topic,
            readers: gossip.readers(),
            local_account_id,
            device: Arc::clone(device),
            greeted: AtomicBool::new(false),
            requesting: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            answered: AtomicBool::new(false),
            answered_accounts: Mutex::default(),
        })
    }

    /// Greets the peer when it reads the Space topic (see the module doc's
    /// "Sessions").
    pub(super) fn start(&self, queue: &WriterQueue) {
        self.greet(queue);
    }

    /// The peer may read `gained` now and could not before; the session
    /// greets it once the Space topic is among them.
    pub(super) fn topics_gained(&self, gained: &BTreeSet<RoomScopeId>, queue: &WriterQueue) {
        if gained.contains(&self.topic) {
            self.greet(queue);
        }
    }

    /// SYNC-ROBUST: sends again, on the session's anti-entropy round, a
    /// greeting or an answer the writer refused a frame of (see the module
    /// doc's "Sessions").
    pub(super) fn retry(&self, queue: &WriterQueue) -> Result<(), ScopedSyncError> {
        self.greet(queue);
        self.answer(queue)
    }

    /// This device's card and, when due, a request (see the module doc's
    /// "Sessions"); nothing while the peer does not read the Space topic,
    /// and nothing more once every frame of a greeting was queued.
    fn greet(&self, queue: &WriterQueue) {
        if self.greeted.load(Ordering::Acquire) || !self.readers.reads(self.peer, &self.topic) {
            return;
        }
        let mut frames = local_card(&self.app, self.room_id, &self.device)
            .map(|card| card_frames(self.topic, vec![card]))
            .unwrap_or_default();
        let request = self.requesting.load(Ordering::Acquire)
            || self.missing_cards().is_some_and(|missing| {
                self.app
                    .scoped_room_runtime
                    .member_profiles()
                    .should_request(self.room_id, &missing, Instant::now())
            });
        if request {
            self.requesting.store(true, Ordering::Release);
            frames.push(profile_frame(RoomScopedFrameKind::MemberProfilesRequest {
                topic: self.topic,
            }));
        }
        let mut queued = true;
        for frame in frames {
            match queue.enqueue_live(frame) {
                Ok(taken) => queued &= taken,
                Err(error) => {
                    queued = false;
                    tracing::debug!(?error, "scoped member profiles: a frame did not encode");
                }
            }
        }
        if queued {
            self.greeted.store(true, Ordering::Release);
        }
    }

    /// The current members but itself whose stored card this device lacks;
    /// `None` when it cannot tell.
    fn missing_cards(&self) -> Option<BTreeSet<AccountId>> {
        let state = governance::state(&self.app, self.room_id).ok()?;
        let held = held(&self.app, self.room_id);
        Some(
            state
                .members()
                .map(|(account_id, _)| account_id)
                .filter(|account_id| {
                    *account_id != self.local_account_id && !held.contains_key(account_id)
                })
                .collect(),
        )
    }

    /// Takes the cards of a `MemberProfiles` frame the peer sent on `topic`
    /// (see the module doc's "Sessions"): each checked before it is stored,
    /// the stored ones forwarded. Nothing when `topic` is not the Space's or
    /// the peer may not read it.
    ///
    /// Unsolicited card pushes are bounded as presence frames are: by the
    /// session's live-queue budget, which drops what a busy peer cannot take.
    pub(super) fn received(&self, topic: RoomScopeId, cards: Vec<RoomMemberProfileCard>) {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let mut space: Option<Option<Arc<GovernanceState>>> = None;
        let mut taken = Vec::new();
        for card in cards {
            let unsigned = &card.unsigned;
            if unsigned.room_id != self.room_id || unsigned.account_id == self.local_account_id {
                continue;
            }
            let state_of_space =
                space.get_or_insert_with(|| governance::state(&self.app, self.room_id).ok());
            if !state_of_space
                .as_ref()
                .is_some_and(|state| state.is_member(unsigned.account_id))
                || !signed_by_member(&self.app, &card)
            {
                continue;
            }
            match self.app.store().put_room_scoped_member_profile(&card) {
                Ok(RoomScopedMemberProfilePut::Stored) => taken.push(card),
                Ok(RoomScopedMemberProfilePut::Unchanged) => {}
                Err(error) => {
                    tracing::debug!(?error, "scoped member profiles: a card was not stored");
                }
            }
        }
        if taken.is_empty() {
            return;
        }
        self.app
            .scoped_room_runtime
            .member_profiles()
            .forget_held(self.room_id);
        let _ = self.app.publish_state_invalidation(
            self.local_account_id,
            [StateInvalidationScope::Space {
                room_id: self.room_id,
            }],
        );
        let queues = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .session_queues(self.room_id, &self.topic, Some(self.peer));
        for (_, queue) in queues {
            send_frames(&queue, card_frames(self.topic, taken.clone()));
        }
    }

    /// Answers the peer's first `MemberProfilesRequest` on `topic` (see the
    /// module doc's "Sessions"); nothing when `topic` is not the Space's, the
    /// peer may not read it or the session answered before.
    pub(super) fn requested(
        &self,
        topic: RoomScopeId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        self.asked.store(true, Ordering::Release);
        self.answer(queue)
    }

    /// The answer to the peer's request, while it asked and no answer had a
    /// card of every account queued: the stored card of every current member
    /// but the peer, and this device's own, but those of accounts an earlier
    /// round queued. Stops at the first frame the writer refuses; the next
    /// round goes on from there (see the module doc's "Sessions").
    fn answer(&self, queue: &WriterQueue) -> Result<(), ScopedSyncError> {
        if !self.asked.load(Ordering::Acquire) || self.answered.load(Ordering::Acquire) {
            return Ok(());
        }
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return Ok(());
        };
        let mut sent = self
            .answered_accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut cards: Vec<RoomMemberProfileCard> = stored_cards(&self.app, self.room_id)
            .into_iter()
            .filter(|card| {
                let account_id = card.unsigned.account_id;
                account_id != self.peer && state.is_member(account_id)
            })
            .collect();
        cards.extend(local_card(&self.app, self.room_id, &self.device));
        cards.retain(|card| !sent.contains(&card.unsigned.account_id));
        for frame in card_frames(self.topic, cards) {
            let accounts = frame_accounts(&frame);
            if !queue.enqueue_live(frame)? {
                return Ok(());
            }
            sent.extend(accounts);
        }
        self.answered.store(true, Ordering::Release);
        Ok(())
    }
}

impl ScopedRoomUseCases {
    /// Plan slice FF1: the personal friend code the current member
    /// `account_id` of `room_id` shares in its stored card, if it shares one
    /// (see the module doc's "The friend code").
    pub fn member_friend_code(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<ShortCode>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(account_id) {
            return Ok(None);
        }
        Ok(stored_card(&self.app, room_id, account_id)
            .and_then(|card| card.unsigned.friend_code)
            .and_then(|code| ShortCode::parse(code.as_str()).ok()))
    }

    /// Test round 1, T9: the newest card this device holds of `account_id`
    /// in any Space the local account and it are both current members of:
    /// its profile revision and its small avatar, if it carries one (see the
    /// module doc's "Reads"). `None` when no such card is held.
    pub fn member_avatar(
        &self,
        account_id: AccountId,
    ) -> Option<(u64, Option<ProfileSmallAvatar>)> {
        let local_account_id = self
            .app
            .scoped_room_runtime
            .local_account_id(self.app.store())
            .ok()?;
        let rooms = match self.app.store().room_scoped_known_rooms() {
            Ok(rooms) => rooms,
            Err(error) => {
                tracing::debug!(?error, "scoped member profiles: listing the Spaces failed");
                return None;
            }
        };
        // The newest card first, by its profile revision; a card of a Space
        // either account left does not count. Membership is checked first
        // (plan P-SPACE-SCALE R-SPACE-5), so a left Space never loads its
        // cards.
        let mut newest: Option<(RoomId, HeldCard)> = None;
        for room_id in rooms {
            let members = governance::state(&self.app, room_id).is_ok_and(|state| {
                state.is_member(local_account_id) && state.is_member(account_id)
            });
            if !members {
                continue;
            }
            let Some(card) = held(&self.app, room_id).get(&account_id).cloned() else {
                continue;
            };
            if newest
                .as_ref()
                .is_some_and(|(_, best)| best.profile_revision >= card.profile_revision)
            {
                continue;
            }
            newest = Some((room_id, card));
        }
        let (room_id, card) = newest?;
        if !card.has_avatar {
            return Some((card.profile_revision, None));
        }
        let card = stored_card(&self.app, room_id, account_id)?.unsigned;
        Some((card.profile_revision, card.small_avatar))
    }

    /// Plan slice S47b: sends this device's current card, signed by
    /// `device`, to every session of every peer that reads the Space
    /// topic of every Space this device holds a session in -- what a new
    /// profile of the local account asks (see `member_profiles`'s module
    /// doc). Best effort: a Space whose card does not sign is skipped.
    pub fn announce_member_profile(&self, device: &DeviceKeyBundle) {
        self.app
            .scoped_room_runtime
            .member_profiles()
            .forget_local_profile();
        let rooms = match self.app.store().room_scoped_known_rooms() {
            Ok(rooms) => rooms,
            Err(error) => {
                tracing::debug!(?error, "scoped member profiles: listing the Spaces failed");
                return;
            }
        };
        for room_id in rooms {
            let Ok(topic) = derive_room_scope_id(&authoring::space_scope(room_id)) else {
                continue;
            };
            let queues = self
                .app
                .scoped_room_runtime
                .voice_presence()
                .session_queues(room_id, &topic, None);
            if queues.is_empty() {
                continue;
            }
            let Some(card) = local_card(&self.app, room_id, device) else {
                continue;
            };
            for (_, queue) in queues {
                send_frames(&queue, card_frames(topic, vec![card.clone()]));
            }
        }
    }
}

/// Plan slice S47b: the display name of every current member of `room_id`
/// this device knows -- the local account's from its own profile, every
/// other member's from its stored card -- for the member list, voice
/// participants and message authors.
pub(super) fn member_display_names(
    app: &HubApp,
    room_id: RoomId,
    state: &GovernanceState,
    local_account_id: AccountId,
) -> BTreeMap<AccountId, String> {
    let mut names: BTreeMap<AccountId, String> = held(app, room_id)
        .iter()
        .filter(|(account_id, _)| state.is_member(**account_id))
        .map(|(account_id, card)| (*account_id, card.display_name.clone()))
        .collect();
    if let Some(profile) = local_profile(app, local_account_id) {
        names.insert(local_account_id, profile.display_name.as_str().to_owned());
    }
    names
}

/// What a member list says of a member's profile photo without reading it
/// (test round 1, T9): the profile revision of the card this device holds of
/// it, and whether that card carries a photo. A view keys its read of the
/// photo (`ScopedRoomUseCases::member_avatar`) by the revision, so a list of
/// hundreds of members costs no read per row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PhotoMark {
    pub(super) profile_revision: u64,
    pub(super) has_avatar: bool,
}

/// Test round 1, T9: the [`PhotoMark`] of every current member of `room_id`
/// this device holds a card of -- the local account's from its own profile,
/// every other member's from its stored card -- from the cards
/// [`member_display_names`] reads, so it adds no store read.
pub(super) fn member_photo_marks(
    app: &HubApp,
    room_id: RoomId,
    state: &GovernanceState,
    local_account_id: AccountId,
) -> BTreeMap<AccountId, PhotoMark> {
    let mut marks: BTreeMap<AccountId, PhotoMark> = held(app, room_id)
        .iter()
        .filter(|(account_id, _)| state.is_member(**account_id))
        .map(|(account_id, card)| {
            (
                *account_id,
                PhotoMark {
                    profile_revision: card.profile_revision,
                    has_avatar: card.has_avatar,
                },
            )
        })
        .collect();
    if let Some(profile) = local_profile(app, local_account_id) {
        // A photo that is no small avatar is left out of this device's card.
        let has_avatar = profile
            .small_avatar
            .as_ref()
            .is_some_and(|avatar| inspect_small_avatar(avatar.as_slice()).is_ok());
        marks.insert(
            local_account_id,
            PhotoMark {
                profile_revision: profile.revision,
                has_avatar,
            },
        );
    }
    marks
}

/// Drops the stored cards of `room_id`'s accounts that are no members of
/// `state` any more (see the module doc's "Removal").
pub(super) fn drop_lost(app: &HubApp, room_id: RoomId, state: &GovernanceState) {
    let lost: Vec<AccountId> = held(app, room_id)
        .keys()
        .filter(|account_id| !state.is_member(**account_id))
        .copied()
        .collect();
    if lost.is_empty() {
        return;
    }
    if let Err(error) = app
        .store()
        .delete_room_scoped_member_profiles(room_id, &lost)
    {
        tracing::debug!(
            ?error,
            "scoped member profiles: dropping removed members failed"
        );
    }
    app.scoped_room_runtime
        .member_profiles()
        .forget_held(room_id);
}

/// Drops every stored card of `room_id`, which the local account left or was
/// removed from (see the module doc's "Removal").
pub(super) fn clear(app: &HubApp, room_id: RoomId) {
    if let Err(error) = app.store().clear_room_scoped_member_profiles(room_id) {
        tracing::debug!(
            ?error,
            "scoped member profiles: clearing a left Space failed"
        );
    }
    app.scoped_room_runtime
        .member_profiles()
        .forget_held(room_id);
}

/// This device's card for `room_id` (see the module doc's "This device's
/// card"); `None` without a profile, a clock or an authority, or when the
/// profile's name makes no valid card. A photo that is no small avatar -- a
/// sibling device's of another build, say -- is left out, not the card.
fn local_card(
    app: &Arc<HubApp>,
    room_id: RoomId,
    device: &DeviceKeyBundle,
) -> Option<RoomMemberProfileCard> {
    let now_ms = presence_now_ms()?;
    let account_id = app.scoped_room_runtime.local_account_id(app.store()).ok()?;
    let profile = local_profile(app, account_id)?;
    let authority = app.scoped_rooms().local_account_authority(room_id).ok()?;
    let manifest = authority.current_manifest();
    let signed = device.sign_room_member_profile_card(RoomMemberProfileCardUnsigned {
        version: WireVersion::new(),
        room_id,
        account_id,
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        profile_revision: profile.revision,
        display_name: profile.display_name,
        issued_at_ms: now_ms,
        friend_code: local_friend_code(app),
        small_avatar: profile
            .small_avatar
            .filter(|avatar| inspect_small_avatar(avatar.as_slice()).is_ok()),
    });
    match signed {
        Ok(card) => Some(card),
        Err(error) => {
            tracing::debug!(
                ?error,
                "scoped member profiles: this device's card did not sign"
            );
            None
        }
    }
}

/// Plan slice FF1: the personal friend code this device keeps, as a card
/// carries it.
fn local_friend_code(app: &HubApp) -> Option<MemberFriendCode> {
    let code = app.short_codes().current_friend_code().ok().flatten()?;
    MemberFriendCode::new(code.as_str().as_bytes().try_into().ok()?)
}

/// The local account's current profile, kept by this app's member profile
/// exchange (see [`ScopedMemberProfiles::local_profile`]).
fn local_profile(app: &HubApp, account_id: AccountId) -> Option<ProfileView> {
    app.scoped_room_runtime
        .member_profiles()
        .local_profile(app, account_id)
}

/// Whether `card` carries its signer device's signature under the exact
/// manifest of its member's accepted authority.
fn signed_by_member(app: &Arc<HubApp>, card: &RoomMemberProfileCard) -> bool {
    let unsigned = &card.unsigned;
    app.scoped_rooms()
        .resolve_authority(unsigned.room_id, unsigned.account_id)
        .is_ok_and(|authority| {
            verify_room_member_profile_card(card, authority.current_manifest()).is_ok()
        })
}

/// What `room_id`'s stored cards say (see [`ScopedMemberProfiles::held`]).
fn held(app: &HubApp, room_id: RoomId) -> Arc<BTreeMap<AccountId, HeldCard>> {
    app.scoped_room_runtime.member_profiles().held(app, room_id)
}

/// `account_id`'s stored card in `room_id`; none when the read fails.
fn stored_card(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
) -> Option<RoomMemberProfileCard> {
    app.store()
        .room_scoped_member_profile(room_id, account_id)
        .unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "scoped member profiles: reading a stored card failed"
            );
            None
        })
}

/// `room_id`'s stored cards; none when the read fails.
fn stored_cards(app: &HubApp, room_id: RoomId) -> Vec<RoomMemberProfileCard> {
    app.store()
        .room_scoped_member_profiles(room_id)
        .unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "scoped member profiles: reading the stored cards failed"
            );
            Vec::new()
        })
}

/// `cards` as `MemberProfiles` frames on `topic`: in account order, one card
/// per account, at most [`MEMBER_PROFILES_SNAPSHOT_MAX_CARDS`] in all and
/// [`ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS`] per frame.
pub(super) fn card_frames(
    topic: RoomScopeId,
    mut cards: Vec<RoomMemberProfileCard>,
) -> Vec<RoomScopedFrame> {
    cards.sort_by_key(|card| card.unsigned.account_id);
    cards.dedup_by_key(|card| card.unsigned.account_id);
    cards.truncate(MEMBER_PROFILES_SNAPSHOT_MAX_CARDS);
    cards
        .chunks(ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS)
        .filter_map(|chunk| RoomScopedMemberProfileCards::new(chunk.to_vec()).ok())
        .map(|cards| profile_frame(RoomScopedFrameKind::MemberProfiles { topic, cards }))
        .collect()
}

/// The accounts whose cards `frame`, a `MemberProfiles` frame, carries.
fn frame_accounts(frame: &RoomScopedFrame) -> Vec<AccountId> {
    match &frame.kind {
        RoomScopedFrameKind::MemberProfiles { cards, .. } => cards
            .as_slice()
            .iter()
            .map(|card| card.unsigned.account_id)
            .collect(),
        _ => Vec::new(),
    }
}

fn profile_frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

fn send_frames(queue: &WriterQueue, frames: Vec<RoomScopedFrame>) {
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame) {
            tracing::debug!(?error, "scoped member profiles: a frame did not encode");
        }
    }
}

#[cfg(test)]
mod tests {
    //! The request book on its own (plan P-SPACE-SCALE R-SPACE-10): when a
    //! greeting asks for cards, on a hand-moved monotonic clock.

    use super::*;

    const ROOM: RoomId = RoomId::from_bytes([3; 32]);

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn missing(accounts: &[AccountId]) -> BTreeSet<AccountId> {
        accounts.iter().copied().collect()
    }

    #[test]
    fn a_member_who_never_has_a_card_is_asked_for_once() {
        let profiles = ScopedMemberProfiles::default();
        let now = Instant::now();
        let without_card = missing(&[account(1)]);
        assert!(profiles.should_request(ROOM, &without_card, now));
        for rotation in 1..=100_u64 {
            let at = now + Duration::from_secs(75 * rotation);
            assert!(
                !profiles.should_request(ROOM, &without_card, at),
                "session rotation {rotation} asked again"
            );
        }
    }

    #[test]
    fn the_first_request_after_start_asks_with_nothing_missing() {
        let profiles = ScopedMemberProfiles::default();
        let now = Instant::now();
        assert!(profiles.should_request(ROOM, &BTreeSet::new(), now));
        assert!(!profiles.should_request(ROOM, &BTreeSet::new(), now));
        let other_room = RoomId::from_bytes([4; 32]);
        assert!(profiles.should_request(other_room, &BTreeSet::new(), now));
    }

    #[test]
    fn a_newly_missing_member_asks_once_more() {
        let profiles = ScopedMemberProfiles::default();
        let now = Instant::now();
        assert!(profiles.should_request(ROOM, &missing(&[account(1)]), now));
        let joined = missing(&[account(1), account(2)]);
        let later = now + Duration::from_secs(60);
        assert!(profiles.should_request(ROOM, &joined, later));
        assert!(!profiles.should_request(ROOM, &joined, later + Duration::from_secs(60)));
    }

    #[test]
    fn a_member_missing_again_after_its_card_came_is_asked_for() {
        let profiles = ScopedMemberProfiles::default();
        let now = Instant::now();
        assert!(profiles.should_request(ROOM, &missing(&[account(1)]), now));
        assert!(!profiles.should_request(ROOM, &BTreeSet::new(), now));
        assert!(profiles.should_request(ROOM, &missing(&[account(1)]), now));
    }

    #[test]
    fn the_back_off_runs_out_doubling_up_to_its_cap() {
        let profiles = ScopedMemberProfiles::default();
        let start = Instant::now();
        let without_card = missing(&[account(1)]);
        assert!(profiles.should_request(ROOM, &without_card, start));

        let hour = Duration::from_secs(60 * 60);
        let first_due = start + 6 * hour;
        assert!(!profiles.should_request(ROOM, &without_card, first_due - hour));
        assert!(profiles.should_request(ROOM, &without_card, first_due));

        let second_due = first_due + 12 * hour;
        assert!(!profiles.should_request(ROOM, &without_card, second_due - hour));
        assert!(profiles.should_request(ROOM, &without_card, second_due));

        let third_due = second_due + 24 * hour;
        assert!(!profiles.should_request(ROOM, &without_card, third_due - hour));
        assert!(profiles.should_request(ROOM, &without_card, third_due));

        let capped_due = third_due + 24 * hour;
        assert!(!profiles.should_request(ROOM, &without_card, capped_due - hour));
        assert!(profiles.should_request(ROOM, &without_card, capped_due));
    }
}
