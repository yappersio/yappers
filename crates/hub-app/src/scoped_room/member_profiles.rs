//! Plan slice S47b (ADR 0039): the display name each member of a Space shows
//! the others, as a redacted room member profile card
//! (`hub_core::room_member_profile_card`) its own device signed for that
//! Space. About, status and avatar stay with accepted contacts
//! (`crate::profile_publication`); a card carries the name alone.
//!
//! ## This device's card
//!
//! Signed when it is sent, never stored: the local account's current
//! profile name and revision, under the manifest of the account authority
//! the Space's sessions present (`ScopedRoomUseCases::local_account_authority`),
//! by the device key the sessions run with, created at the presence clock's
//! now. An account without a profile sends none.
//!
//! ## Sessions
//!
//! Every session greets its peer once the peer reads the Space topic -- as
//! the session starts, or as soon as the peer's topics grow to it
//! (`gossip::PeerTopicsWatch`), as presence does -- with this device's card
//! and, when this device holds no card of some other current member or has
//! not asked in this Space since the app started, a `MemberProfilesRequest`
//! (frame 32). A session answers one request, the first, with the stored
//! card of every current member but the asker, and this device's own, at
//! most [`MEMBER_PROFILES_SNAPSHOT_MAX_CARDS`], in frames of eight. A peer
//! that does not read the Space topic -- no member, or a removed one -- is
//! neither greeted nor answered, and its frames are dropped whole. A
//! greeting or an answer counts as sent only once the writer queued every
//! frame of it; one it refused a frame of goes out again on the session's
//! next anti-entropy round (`SessionMemberProfiles::retry`), so a peer
//! behind at the wrong moment does not go without names for the session.
//!
//! A `MemberProfiles` card (frame 31) is taken only when it names this
//! Space, is not this account's own, names a current member, verifies
//! against the exact manifest of that member's accepted authority
//! (`hub_crypto::verify_room_member_profile_card`) and carries a higher
//! profile revision than the stored one, or the same revision with another
//! friend code, issued later
//! (`hub_store::Store::put_room_scoped_member_profile`). A card taken goes
//! at once to the newest session of every other peer that reads the Space
//! topic, so a rename crosses the Space session by session; the Space's
//! member list is invalidated.
//!
//! A new profile of this device reaches every Space it holds a session in
//! through [`ScopedRoomUseCases::announce_member_profile`], which
//! `crate::profile_publication`'s runtime calls when the profile revision
//! moves, and the account network when the personal friend code is created
//! or rotated. Every frame travels on the droppable live class: a card lost
//! to a busy session comes again with the next session's greeting.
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

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_core::{
    ids::{AccountId, RoomId, RoomScopeId},
    limits::{MEMBER_PROFILES_SNAPSHOT_MAX_CARDS, ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS},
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

use crate::{HubApp, StateInvalidationScope};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    sync::{ScopedSyncError, WriterQueue},
    voice_presence::presence_now_ms,
};

/// This app's member profile exchange (see the module doc): the Spaces it
/// asked a peer for cards in since it started, and the local account's
/// profile its cards and member lists name it by.
#[derive(Default)]
pub(super) struct ScopedMemberProfiles {
    requested: Mutex<BTreeSet<RoomId>>,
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

    /// Drops the kept local profile: the profile changed.
    fn forget_local_profile(&self) {
        *self
            .local_profile
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Whether a greeting in `room_id` asks for cards, `missing` telling
    /// whether this device lacks the card of some other current member;
    /// notes the Space as asked when it does.
    fn should_request(&self, room_id: RoomId, missing: bool) -> bool {
        let mut requested = self
            .requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        requested.insert(room_id) || missing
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
    /// Whether the peer asked for cards.
    asked: AtomicBool,
    /// Whether the session answered its peer's request, every frame of it
    /// queued.
    answered: AtomicBool,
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
            asked: AtomicBool::new(false),
            answered: AtomicBool::new(false),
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
        let missing = self.missing_cards();
        if self
            .app
            .scoped_room_runtime
            .member_profiles()
            .should_request(self.room_id, missing)
        {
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

    /// Whether this device lacks the stored card of some current member but
    /// itself; `true` when it cannot tell.
    fn missing_cards(&self) -> bool {
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return true;
        };
        let held: BTreeSet<AccountId> = stored_cards(&self.app, self.room_id)
            .into_iter()
            .map(|card| card.unsigned.account_id)
            .collect();
        state.members().any(|(account_id, _)| {
            account_id != self.local_account_id && !held.contains(&account_id)
        })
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

    /// The answer to the peer's request, while it asked and no answer had
    /// every frame queued: the stored card of every current member but the
    /// peer, and this device's own.
    fn answer(&self, queue: &WriterQueue) -> Result<(), ScopedSyncError> {
        if !self.asked.load(Ordering::Acquire) || self.answered.load(Ordering::Acquire) {
            return Ok(());
        }
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return Ok(());
        };
        let mut cards: Vec<RoomMemberProfileCard> = stored_cards(&self.app, self.room_id)
            .into_iter()
            .filter(|card| {
                let account_id = card.unsigned.account_id;
                account_id != self.peer && state.is_member(account_id)
            })
            .collect();
        cards.extend(local_card(&self.app, self.room_id, &self.device));
        let mut queued = true;
        for frame in card_frames(self.topic, cards) {
            queued &= queue.enqueue_live(frame)?;
        }
        if queued {
            self.answered.store(true, Ordering::Release);
        }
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
        Ok(stored_cards(&self.app, room_id)
            .into_iter()
            .find(|card| card.unsigned.account_id == account_id)
            .and_then(|card| card.unsigned.friend_code)
            .and_then(|code| ShortCode::parse(code.as_str()).ok()))
    }

    /// Plan slice S47b: sends this device's current card, signed by
    /// `device`, to the newest session of every peer that reads the Space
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
    let mut names: BTreeMap<AccountId, String> = stored_cards(app, room_id)
        .into_iter()
        .filter(|card| state.is_member(card.unsigned.account_id))
        .map(|card| {
            (
                card.unsigned.account_id,
                card.unsigned.display_name.as_str().to_owned(),
            )
        })
        .collect();
    if let Some(profile) = local_profile(app, local_account_id) {
        names.insert(local_account_id, profile.display_name.as_str().to_owned());
    }
    names
}

/// Drops the stored cards of `room_id`'s accounts that are no members of
/// `state` any more (see the module doc's "Removal").
pub(super) fn drop_lost(app: &HubApp, room_id: RoomId, state: &GovernanceState) {
    let lost: Vec<AccountId> = stored_cards(app, room_id)
        .into_iter()
        .map(|card| card.unsigned.account_id)
        .filter(|account_id| !state.is_member(*account_id))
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
}

/// This device's card for `room_id` (see the module doc's "This device's
/// card"); `None` without a profile, a clock or an authority, or when the
/// profile's name makes no valid card.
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
