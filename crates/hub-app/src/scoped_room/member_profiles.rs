//! Plan slice S47b (ADR 0039) and P-PRESENCE-SCALE section 3: the display
//! name and photo each member of a Space shows the others, as a redacted
//! room member profile card (`hub_core::room_member_profile_card`) its own
//! device signed for that Space. About and status stay with accepted
//! contacts (`crate::profile_publication`); a card carries the name and, in
//! its extension region, the photo's hash and length -- never the photo
//! itself, and no friend code (owner decision R-FRIEND-1).
//!
//! ## This device's card
//!
//! Signed when it is sent, never stored: the local account's current
//! profile name, photo and revision, under the manifest of the account
//! authority the Space's sessions present
//! (`ScopedRoomUseCases::local_account_authority`), by the device key the
//! sessions run with, created at the presence clock's now. An account
//! without a profile sends none.
//!
//! ## Sessions
//!
//! Every session greets its peer once the peer reads the Space topic -- as
//! the session starts, or as soon as the peer's topics grow to it
//! (`gossip::PeerTopicsWatch`), as presence does -- with this device's card
//! and a `MemberCardsRequest` for the peer's own card newer than the one
//! held: the peer's greeting may have come before this device could check
//! it (a joiner holds the Space's state only after its peer admitted it), and
//! the answer is the one card it dropped, or nothing. Nothing asks for a
//! Space's cards wholesale. A greeting the writer refused goes out again on
//! the session's next anti-entropy round (`SessionMemberProfiles::retry`).
//!
//! A `MemberProfiles` card (frame 31) is taken only when it names this
//! Space, is not this account's own, names a current member, verifies
//! against the exact manifest of that member's accepted authority
//! (`hub_crypto::verify_room_member_profile_card`) and carries a higher
//! profile revision than the stored one
//! (`hub_store::Store::put_room_scoped_member_profile`). A card taken
//! unasked -- a greeting, or one forwarded -- goes at once to every session
//! of every other peer that reads the Space topic, so a rename crosses the
//! Space session by session, once per revision; one this device asked for
//! is kept, not forwarded. Each stored card invalidates its member's row
//! alone (`StateInvalidationScope::SpaceMemberProfile`), never the whole Space.
//!
//! ## Cards for the rows on screen
//!
//! The member list asks for the cards of the rows it shows
//! ([`ScopedRoomUseCases::request_member_cards`], at most
//! [`ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED`] accounts), naming the profile
//! revision it holds of each (`MemberCardsRequest`, frame 46), of up to
//! [`CARD_REQUEST_PEERS`] sessions of the Space. An account asked for less
//! than [`CARD_REQUEST_INTERVAL`] ago is not asked again. A peer answers
//! with the cards it holds that are newer than the revision named -- its
//! own included -- in `MemberProfiles` frames, never truncated, and leaves
//! out the rest. Cards travel on the repair class
//! (`sync::WriterQueue::enqueue_live`).
//!
//! ## Photos
//!
//! A card names its photo by hash ([`MemberPhoto`]): the BLAKE3 hash of the
//! small avatar's bytes, which is its blob's hash in the content store. A
//! member's own device keeps its photo there under the content id
//! [`derive_member_photo_content_id`] names
//! ([`custody_own_member_photo`]), and serves it as a Space avatar is
//! served: through an attachment permit whose origin is the photo's hash,
//! granted only to a current member, for a photo a current member's card
//! in the Space names, and only while this device holds it
//! ([`member_photo_permit`]). A device fetching a photo keeps the copy it
//! verified, which it serves in turn
//! (`crate::AccountAttachmentFetcher::fetch_scoped_member_photo`).
//!
//! Owner decision 2026-10-24: photos are latest-state only, as cards are. A
//! fetched copy of a photo goes once no stored card of its member in any
//! Space names it -- a newer card names another, or the member's cards were
//! dropped ([`release_member_blobs`]) -- and the local account's own old
//! photos go once its profile shows another ([`custody_own_member_photo`]).
//!
//! ## The friend invite
//!
//! Owner decision R-FRIEND-1 (2026-10-06): a card carries no friend code,
//! so a request a member sends from a Space counts as one from a Space we
//! share, never as one from someone holding our code. A member asks this
//! device for the account's friend invite over their session, in one
//! click, as on Discord (`super::sync`'s "Member invite requests"), and this
//! device hands it out only to a current member past its newcomer
//! probation while the account lets members of Spaces it shares send it
//! requests ([`ScopedRoomUseCases::member_invite_for`]).
//!
//! Backlog item 7h: whether a request from a member counts as from a Space
//! shared with the recipient, and whether a newcomer on probation may send
//! one, are read here too (`crate::friend_request_policy`).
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
//! Member lists never decode a card. This app keeps, per Space, the names
//! rows of its stored cards (`hub_store::RoomScopedMemberName`: name,
//! profile revision and photo), read once from the store and then updated
//! in place by every card this module stores or drops
//! ([`ScopedMemberProfiles`]), so a new card costs one row, never a reload.
//! #52: beside them a word index -- each word start of a lowercased name,
//! at most [`NAME_INDEX_WORDS`] per name -- answers a picker's search by a
//! bounded range read ([`member_name_search`]), updated with the row it
//! indexes.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bot_commands::{BotCommandsRef, derive_bot_commands_content_id},
    domain::ProfileSmallAvatar,
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED,
        ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS,
    },
    profile_avatar::inspect_small_avatar,
    room_member_profile_card::{
        MemberCardExt, MemberPhoto, RoomMemberProfileCard, RoomMemberProfileCardUnsigned,
        derive_member_photo_content_id,
    },
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedMemberInviteCard,
        RoomScopedMemberProfileCards, RoomScopedWantedCard, RoomScopedWantedCards,
    },
    view::ProfileView,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, verify_room_member_profile_card};
use hub_net::FilesystemBlobStore;
use hub_room::{GovernanceState, NEWCOMER_PROBATION_MS, within_newcomer_probation};
use hub_store::{
    MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobOwnerRemoval, RoomScopedMemberName, RoomScopedMemberProfilePut,
};
use tokio::{io::AsyncReadExt, time::Instant};

use crate::{HubApp, StateInvalidationScope};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance, index,
    sync::{ScopedSyncError, WriterQueue},
    voice_presence::presence_now_ms,
};

/// Backlog item 7h and 6e E3: whether `account_id` is a newcomer on
/// probation in the Space `state` governs at `now_ms`: a member who joined
/// less than a day ago (`hub_room::NEWCOMER_PROBATION_MS`, from its
/// incarnation's join time) in a Space with a new-member wait in force,
/// unless it holds a permission that exempts it from the wait. While it is,
/// it sends no friend request from the Space to a member who is not a
/// friend ([`ScopedRoomUseCases::may_request_member`]), a request from it
/// does not count as from a Space shared with the recipient
/// ([`ScopedRoomUseCases::shares_space_with`]), and its messages carry no
/// links, attachments or mass mentions (`super::probation`).
pub(crate) fn on_newcomer_probation(
    state: &GovernanceState,
    account_id: AccountId,
    now_ms: u64,
) -> bool {
    newcomer_until(state, account_id, now_ms).is_some()
}

/// When `account_id`'s newcomer probation in `state` ends, while it is on
/// probation at `now_ms` ([`on_newcomer_probation`]). #56: an explicitly
/// assigned role giving `attach_files` vouches for a newcomer; the Everyone
/// mask does not.
pub(crate) fn newcomer_until(
    state: &GovernanceState,
    account_id: AccountId,
    now_ms: u64,
) -> Option<u64> {
    if index::pacing_exempt(state, account_id) {
        return None;
    }
    let vouched = state.member_roles(account_id).into_iter().any(|role_id| {
        state
            .role(role_id)
            .is_some_and(|role| role.permissions.contains(RoomPermissions::ATTACH_FILES))
    });
    if vouched {
        return None;
    }
    let membership = state.membership(account_id)?;
    let joined_at_ms = state.joined_at(membership)?;
    within_newcomer_probation(
        now_ms,
        joined_at_ms,
        state.moderation().new_member_wait_minutes_at(now_ms),
    )
    .then(|| joined_at_ms.saturating_add(NEWCOMER_PROBATION_MS))
}

/// How many sessions of a Space one card request goes to (see the module
/// doc's "Cards for the rows on screen").
const CARD_REQUEST_PEERS: usize = 3;

/// US-01: the most requests waiting here (of the pending window) that the members of
/// one shared Space may hold before that Space no longer lets a request in without work.
pub(crate) const SPACE_REQUEST_SHARE: usize = 32;

/// F3: the most waiting requests the members of all shared Spaces together may hold before
/// no Space lets a request in without work.
pub(crate) const SPACE_REQUEST_TOTAL: usize = 64;

/// F3: the no-work Space path closes once this many requests wait in all, whoever made them,
/// so the last 32 slots of the window only ever take a request with work: a full window can
/// never be filled without work and refuse a request that brings it.
pub(crate) const SPACE_REQUEST_WINDOW: usize =
    crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS - 32;

/// F3: whether the no-work Space path still has room with `waiting` requests waiting, of which
/// `space_waiting` were made by members of Spaces shared with this account.
fn space_path_has_room(waiting: usize, space_waiting: usize) -> bool {
    space_waiting < SPACE_REQUEST_TOTAL && waiting < SPACE_REQUEST_WINDOW
}

/// US-01: whether the accounts `waiting` here of which `is_member` holds -- one Space's
/// members -- hold fewer than [`SPACE_REQUEST_SHARE`] of the waiting requests.
fn space_has_request_room(
    waiting: &BTreeSet<AccountId>,
    is_member: impl Fn(AccountId) -> bool,
) -> bool {
    waiting
        .iter()
        .filter(|account| is_member(**account))
        .take(SPACE_REQUEST_SHARE)
        .count()
        < SPACE_REQUEST_SHARE
}

/// How long an account asked for is not asked for again, and its card,
/// arriving meanwhile, counts as an answer that is not forwarded.
const CARD_REQUEST_INTERVAL: Duration = Duration::from_secs(60);

/// This app's member profile exchange (see the module doc): per Space the
/// names rows of its stored cards and the accounts recently asked for, and
/// the local account's profile its cards and member lists name it by.
#[derive(Default)]
pub(super) struct ScopedMemberProfiles {
    /// Per Space, its stored cards' names rows (see the module doc's
    /// "Reads"): read from the store once, then updated in place.
    held: Mutex<BTreeMap<RoomId, HeldNames>>,
    /// Per Space, the accounts asked for and when.
    asked: Mutex<BTreeMap<RoomId, BTreeMap<AccountId, Instant>>>,
    /// The local account's profile, read from its account view once and kept
    /// until [`ScopedRoomUseCases::announce_member_profile`] -- which the
    /// profile publication runtime calls whenever the profile revision
    /// moves, a sibling device's write included -- drops it; so greetings,
    /// answers and member lists never read the account view, whose rebuild
    /// every Space handshake would otherwise force.
    local_profile: Mutex<Option<ProfileView>>,
}

/// One Space's names rows, by account, by photo and by word.
#[derive(Default)]
struct HeldNames {
    by_account: BTreeMap<AccountId, RoomScopedMemberName>,
    by_photo: BTreeMap<CiphertextBlobHash, BTreeSet<AccountId>>,
    /// The accounts whose card declares them automated (bots): few, kept as the rows change,
    /// so the member list counts its bots without reading every row.
    automated: BTreeSet<AccountId>,
    /// The accounts whose card names each command list, by the list's hash: what a permit for
    /// a list reads (`super::bot_commands`).
    by_commands: BTreeMap<CiphertextBlobHash, BTreeSet<AccountId>>,
    /// #52: each name from each of its word starts on, lowercased. B11: built
    /// only when a search asks for it, and dropped once no search used it for
    /// [`WORD_INDEX_IDLE`]: a Space no one searches holds no index.
    by_word: Option<BTreeSet<(String, AccountId)>>,
    /// B11: when a search last used `by_word`.
    searched: Option<std::time::Instant>,
}

/// B11: how long a Space's word index outlives its last search.
const WORD_INDEX_IDLE: std::time::Duration = std::time::Duration::from_secs(300);

/// #52: the most word starts of one name the index keeps.
pub(super) const NAME_INDEX_WORDS: usize = 8;

/// Case and accent folding shared by names and queries, including Turkish dotless i.
pub(super) fn fold_name(name: &str) -> String {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    name.trim()
        .nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'ı' { 'i' } else { ch })
        .collect()
}

/// A folded name from each word start, at most NAME_INDEX_WORDS entries.
pub(super) fn name_words(name: &str) -> Vec<String> {
    let name = fold_name(name);
    let mut words = Vec::new();
    let mut previous: Option<char> = None;
    for (offset, character) in name.char_indices() {
        if character.is_alphanumeric() && !previous.is_some_and(char::is_alphanumeric) {
            words.push(name[offset..].to_owned());
            if words.len() == NAME_INDEX_WORDS {
                break;
            }
        }
        previous = Some(character);
    }
    words
}

/// #52: the first of `name`'s word starts `query` (lowercased) begins.
pub(super) fn name_match(name: &str, query: &str) -> Option<String> {
    let query = fold_name(query);
    name_words(name)
        .into_iter()
        .find(|word| word.starts_with(&query))
}

/// #52: what one search read of a Space's names found: the accounts in
/// name order, and where the next read starts after.
pub(super) struct NameSearch {
    pub(super) accounts: Vec<AccountId>,
    pub(super) next: Option<(String, AccountId)>,
}

impl HeldNames {
    /// #52: at most `limit` accounts whose name has a word start `query`
    /// begins, after `after`, reading at most `budget` index rows. An
    /// account counts once, at its first matching word.
    fn search(
        &mut self,
        query: &str,
        after: Option<&(String, AccountId)>,
        limit: usize,
        budget: usize,
    ) -> NameSearch {
        use std::ops::Bound;
        let folded = fold_name(query);
        let query = folded.as_str();
        let start = match after {
            Some(after) => Bound::Excluded(after.clone()),
            None => Bound::Included((query.to_owned(), AccountId::from_bytes([0; 32]))),
        };
        self.searched = Some(std::time::Instant::now());
        let by_account = &self.by_account;
        let by_word = self.by_word.get_or_insert_with(|| {
            by_account
                .values()
                .flat_map(|name| {
                    name_words(&name.display_name)
                        .into_iter()
                        .map(|word| (word, name.account_id))
                })
                .collect()
        });
        let mut accounts = Vec::new();
        let mut last = None;
        for (examined, (word, account_id)) in by_word.range((start, Bound::Unbounded)).enumerate() {
            if !word.starts_with(query) {
                return NameSearch {
                    accounts,
                    next: None,
                };
            }
            if accounts.len() == limit || examined == budget {
                return NameSearch {
                    accounts,
                    next: last,
                };
            }
            last = Some((word.clone(), *account_id));
            let first = by_account
                .get(account_id)
                .and_then(|name| name_match(&name.display_name, query));
            if first.as_deref() == Some(word.as_str()) {
                accounts.push(*account_id);
            }
        }
        NameSearch {
            accounts,
            next: None,
        }
    }

    /// B11: the word index while a search used it recently; an idle one is
    /// dropped here, to be built again by the next search.
    fn live_index(&mut self) -> Option<&mut BTreeSet<(String, AccountId)>> {
        if self
            .searched
            .is_none_or(|searched| searched.elapsed() >= WORD_INDEX_IDLE)
        {
            self.by_word = None;
        }
        self.by_word.as_mut()
    }

    fn insert(&mut self, name: RoomScopedMemberName) {
        self.remove(name.account_id);
        if let Some(by_word) = self.live_index() {
            for word in name_words(&name.display_name) {
                by_word.insert((word, name.account_id));
            }
        }
        if let Some(photo) = name.photo {
            self.by_photo
                .entry(photo.hash)
                .or_default()
                .insert(name.account_id);
        }
        if name.automated {
            self.automated.insert(name.account_id);
        }
        if let Some(commands) = name.commands {
            self.by_commands
                .entry(commands.hash)
                .or_default()
                .insert(name.account_id);
        }
        self.by_account.insert(name.account_id, name);
    }

    fn remove(&mut self, account_id: AccountId) {
        let Some(old) = self.by_account.remove(&account_id) else {
            return;
        };
        self.automated.remove(&account_id);
        if let Some(commands) = old.commands
            && let Some(accounts) = self.by_commands.get_mut(&commands.hash)
        {
            accounts.remove(&account_id);
            if accounts.is_empty() {
                self.by_commands.remove(&commands.hash);
            }
        }
        if let Some(by_word) = self.live_index() {
            for word in name_words(&old.display_name) {
                by_word.remove(&(word, account_id));
            }
        }
        if let Some(photo) = old.photo
            && let Some(accounts) = self.by_photo.get_mut(&photo.hash)
        {
            accounts.remove(&account_id);
            if accounts.is_empty() {
                self.by_photo.remove(&photo.hash);
            }
        }
    }
}

impl ScopedMemberProfiles {
    /// S10/B11: drops `room_id`'s word index once no search used it for
    /// [`WORD_INDEX_IDLE`], on the presence tick rather than only at the next
    /// change.
    pub(super) fn expire_idle_word_index(&self, room_id: RoomId) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(names) = held.get_mut(&room_id) else {
            return;
        };
        if names.by_word.is_some()
            && names
                .searched
                .is_none_or(|searched| searched.elapsed() >= WORD_INDEX_IDLE)
        {
            names.by_word = None;
        }
    }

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
            *kept = match app.current_view(account_id) {
                Ok(view) => view.profile().cloned(),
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

    /// Runs `read` over `room_id`'s names rows (see the module doc's
    /// "Reads"): the kept ones, else the store's, kept. A failed read is
    /// not kept, and reads as no rows.
    fn with_held<T>(
        &self,
        app: &HubApp,
        room_id: RoomId,
        read: impl FnOnce(&mut HeldNames) -> T,
    ) -> T {
        let mut held = self.held();
        if let Some(names) = held.get_mut(&room_id) {
            return read(names);
        }
        match app.store().room_scoped_member_names(room_id) {
            Ok(rows) => {
                let mut names = HeldNames::default();
                for row in rows {
                    names.insert(row);
                }
                read(held.entry(room_id).or_insert(names))
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scoped member profiles: reading the names rows failed"
                );
                read(&mut HeldNames::default())
            }
        }
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<RoomId, HeldNames>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes `card`, just stored, in its Space's kept names rows; nothing
    /// when they are not kept yet, as the store read will name it.
    fn note_stored(&self, card: &RoomMemberProfileCardUnsigned) {
        if let Some(names) = self.held().get_mut(&card.room_id) {
            names.insert(RoomScopedMemberName::of(card));
        }
    }

    /// Drops `accounts` from `room_id`'s kept names rows.
    fn note_dropped(&self, room_id: RoomId, accounts: &[AccountId]) {
        if let Some(names) = self.held().get_mut(&room_id) {
            for account_id in accounts {
                names.remove(*account_id);
            }
        }
    }

    /// SW-16: the store opened its database again in place, from the disk,
    /// losing the cards not on it yet: what [`Self::with_held`] kept of
    /// every Space goes, so each reads the store again and asks its peers
    /// for cards newer than the ones it holds, the accounts asked for
    /// lately included.
    pub(super) fn forget_what_the_store_lost(&self) {
        self.held().clear();
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Drops what [`Self::with_held`] kept of `room_id`.
    fn forget_room(&self, room_id: RoomId) {
        self.held().remove(&room_id);
        self.asked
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

    /// Of `accounts`, those of `room_id` not asked for in the last
    /// [`CARD_REQUEST_INTERVAL`] at `now`, noted as asked now.
    fn to_ask(&self, room_id: RoomId, accounts: Vec<AccountId>, now: Instant) -> Vec<AccountId> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        let room = asked.entry(room_id).or_default();
        room.retain(|_, at| now.saturating_duration_since(*at) < CARD_REQUEST_INTERVAL);
        accounts
            .into_iter()
            .filter(|account_id| {
                if room.contains_key(account_id) {
                    return false;
                }
                room.insert(*account_id, now);
                true
            })
            .collect()
    }

    /// Whether `account_id`'s card in `room_id` was asked for in the last
    /// [`CARD_REQUEST_INTERVAL`] at `now`.
    fn was_asked(&self, room_id: RoomId, account_id: AccountId, now: Instant) -> bool {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .and_then(|room| room.get(&account_id))
            .is_some_and(|at| now.saturating_duration_since(*at) < CARD_REQUEST_INTERVAL)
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
    /// greeting the writer refused a frame of (see the module doc's
    /// "Sessions").
    pub(super) fn retry(&self, queue: &WriterQueue) {
        self.greet(queue);
    }

    /// This device's card, and a request for the peer's own card newer than
    /// the one held (see the module doc's "Sessions"); nothing while the
    /// peer does not read the Space topic, and nothing more once it was
    /// queued.
    fn greet(&self, queue: &WriterQueue) {
        if self.greeted.load(Ordering::Acquire) || !self.readers.reads(self.peer, &self.topic) {
            return;
        }
        let mut frames = card_frames(
            self.topic,
            local_card(&self.app, self.room_id, &self.device)
                .into_iter()
                .collect(),
        );
        if self.peer != self.local_account_id {
            let profiles = self.app.scoped_room_runtime.member_profiles();
            let (held_manifest_generation, held_revision, held_invite_sealed_at_ms) = profiles
                .with_held(&self.app, self.room_id, |names| {
                    names.by_account.get(&self.peer).map_or((0, 0, 0), |name| {
                        (
                            name.manifest_generation,
                            name.profile_revision,
                            name.invite.map_or(0, |invite| invite.sealed_at_ms),
                        )
                    })
                });
            let wanted = RoomScopedWantedCards::new(vec![RoomScopedWantedCard {
                account_id: self.peer,
                held_manifest_generation,
                held_revision,
                held_invite_sealed_at_ms,
            }]);
            if let Ok(wanted) = wanted {
                frames.push(profile_frame(RoomScopedFrameKind::MemberCardsRequest {
                    topic: self.topic,
                    wanted,
                }));
            }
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

    /// Takes the cards of a `MemberProfiles` frame the peer sent on `topic`
    /// (see the module doc's "Sessions"): each checked before it is stored,
    /// the stored ones forwarded unless this device asked for them. Nothing
    /// when `topic` is not the Space's or the peer may not read it.
    ///
    /// Unsolicited card pushes are bounded as presence frames are: by the
    /// session's queue budget, which drops what a busy peer cannot take.
    pub(super) fn received(&self, topic: RoomScopeId, cards: Vec<RoomMemberProfileCard>) {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let profiles = self.app.scoped_room_runtime.member_profiles();
        let now = Instant::now();
        let invite_now = presence_now_ms();
        let mut space: Option<Option<Arc<GovernanceState>>> = None;
        let mut stored = Vec::new();
        let mut forward = Vec::new();
        let mut checked = Vec::new();
        for card in cards {
            let unsigned = &card.unsigned;
            if unsigned.room_id != self.room_id || unsigned.account_id == self.local_account_id {
                continue;
            }
            // #150: a card whose invite is sealed further ahead than the
            // allowed clock skew is neither stored nor forwarded.
            if unsigned.ext.invite.is_some_and(|invite| {
                invite_now.is_none_or(|now_ms| {
                    invite.sealed_at_ms > now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
                })
            }) {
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
            checked.push(card);
        }
        // The whole frame in one store write.
        let puts = match self
            .app
            .store()
            .put_room_scoped_member_profiles(&checked.iter().collect::<Vec<_>>())
        {
            Ok(puts) => puts,
            Err(error) => {
                tracing::debug!(?error, "scoped member profiles: the cards were not stored");
                return;
            }
        };
        release_member_blobs(&self.app, puts.replaced_photos, puts.replaced_commands);
        for (card, outcome) in checked.into_iter().zip(puts.outcomes) {
            let unsigned = &card.unsigned;
            match outcome {
                Ok(RoomScopedMemberProfilePut::Stored) => {
                    stored.push(StateInvalidationScope::SpaceMemberProfile {
                        room_id: self.room_id,
                        account_id: unsigned.account_id,
                    });
                    profiles.note_stored(unsigned);
                    if !profiles.was_asked(self.room_id, unsigned.account_id, now) {
                        forward.push(card);
                    }
                }
                // #150: a newer invite on the same revision is kept for the
                // pull and the next greeting, never re-broadcast to a Space.
                Ok(RoomScopedMemberProfilePut::StoredInviteOnly) => {
                    profiles.note_stored(unsigned);
                }
                Ok(RoomScopedMemberProfilePut::Unchanged) => {}
                Err(error) => {
                    tracing::debug!(?error, "scoped member profiles: a card was not stored");
                }
            }
        }
        if stored.is_empty() {
            return;
        }
        // G7-01: only the rows of the members whose card changed, never the whole Space.
        for scopes in stored.chunks(crate::MAX_STATE_INVALIDATION_SCOPES) {
            let _ = self
                .app
                .publish_state_invalidation(self.local_account_id, scopes.iter().copied());
        }
        if forward.is_empty() {
            return;
        }
        let queues = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .session_queues(self.room_id, &self.topic, Some(self.peer), None);
        for (_, queue) in queues {
            send_frames(&queue, card_frames(self.topic, forward.clone()));
        }
    }

    /// Answers the peer's `MemberCardsRequest` on `topic` (see the module
    /// doc's "Cards for the rows on screen"): the cards this device holds
    /// of `wanted`'s current members newer than the revision named, its own
    /// included. Nothing when `topic` is not the Space's or the peer may
    /// not read it.
    pub(super) fn cards_requested(
        &self,
        topic: RoomScopeId,
        wanted: Vec<RoomScopedWantedCard>,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return Ok(());
        };
        let profiles = self.app.scoped_room_runtime.member_profiles();
        let mut cards = Vec::new();
        let stored: Vec<AccountId> = profiles.with_held(&self.app, self.room_id, |names| {
            wanted
                .iter()
                .filter(|wanted| {
                    wanted.account_id != self.peer
                        && wanted.account_id != self.local_account_id
                        && state.is_member(wanted.account_id)
                        && names
                            .by_account
                            .get(&wanted.account_id)
                            .is_some_and(|name| {
                                (
                                    name.manifest_generation,
                                    name.profile_revision,
                                    name.invite.map_or(0, |invite| invite.sealed_at_ms),
                                ) > (
                                    wanted.held_manifest_generation,
                                    wanted.held_revision,
                                    wanted.held_invite_sealed_at_ms,
                                )
                            })
                })
                .map(|wanted| wanted.account_id)
                .collect()
        });
        if !stored.is_empty() {
            cards.extend(
                self.app
                    .store()
                    .room_scoped_member_cards(self.room_id, &stored)
                    .map_err(ScopedRoomError::from)?,
            );
        }
        let own_wanted = wanted
            .iter()
            .find(|wanted| wanted.account_id == self.local_account_id);
        if let Some(own_wanted) = own_wanted
            && let Some(card) = local_card(&self.app, self.room_id, &self.device)
            && (
                card.unsigned.manifest_generation,
                card.unsigned.profile_revision,
                card.unsigned
                    .ext
                    .invite
                    .map_or(0, |invite| invite.sealed_at_ms),
            ) > (
                own_wanted.held_manifest_generation,
                own_wanted.held_revision,
                own_wanted.held_invite_sealed_at_ms,
            )
        {
            cards.push(card);
        }
        for frame in card_frames(self.topic, cards) {
            queue.enqueue_live(frame)?;
        }
        Ok(())
    }
}

/// P-PRESENCE-SCALE section 3: what this device holds of the photo a
/// member shows in a Space ([`ScopedRoomUseCases::member_photo`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedMemberPhoto {
    /// The member shows no photo there, or this device holds no card of it.
    None,
    /// Its card names a photo this device has not fetched yet
    /// (`crate::AccountAttachmentFetcher::fetch_scoped_member_photo`).
    NotDownloaded,
    /// The photo's bytes, checked against the hash its card names.
    Photo(ProfileSmallAvatar),
}

/// The photo `room_id`'s names rows say `account_id` shows, and whether
/// this device holds its blob under the photo's content id; the local
/// account's own from its profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedMemberPhotoReference {
    pub(crate) photo: MemberPhoto,
    pub(crate) content_id: ContentId,
    pub(crate) available: bool,
}

impl ScopedMemberPhotoReference {
    /// The origin a permit for the photo names: the photo's hash.
    pub(crate) fn origin_operation_id(&self) -> RoomOperationId {
        RoomOperationId::from_bytes(*self.photo.hash.as_bytes())
    }
}

impl ScopedRoomUseCases {
    /// R-FRIEND-1: the friend invite this device hands `peer`, its session
    /// peer in `room_id`, as the canonical bytes of the HubCard it carries
    /// (see the module doc's "The friend invite"): only while the local
    /// account lets members of Spaces it shares send it friend requests and
    /// both are current members of the Space, `peer` past its newcomer
    /// probation ([`on_newcomer_probation`]) and not the local account
    /// itself, and only while this device holds a current card signed by
    /// `device`, or one small enough for an invite. `None` for every
    /// refusal alike, so the answer never tells the setting.
    pub(crate) fn member_invite_for(
        &self,
        room_id: RoomId,
        peer: AccountId,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Option<RoomScopedMemberInviteCard> {
        let local = self.local_account_id().ok()?;
        if peer == local || !self.app.friend_request_sources().from_spaces {
            return None;
        }
        let state = governance::state(&self.app, room_id).ok()?;
        if !state.is_member(local)
            || !state.is_member(peer)
            || on_newcomer_probation(&state, peer, now_ms)
        {
            return None;
        }
        let name = self
            .app
            .short_codes()
            .local_label(local)
            .unwrap_or_default();
        let invite = self.app.current_friend_invite(device, &name).ok()?;
        RoomScopedMemberInviteCard::new(invite.discovery_bytes().to_vec()).ok()
    }

    /// Backlog item 7h: whether `peer` is a current member of a Space the
    /// local account `local` is a member of, and not on newcomer probation
    /// there ([`on_newcomer_probation`]): what makes a friend request from
    /// it one from a Space we share. US-01: only a Space whose members hold
    /// fewer than [`SPACE_REQUEST_SHARE`] of the requests `waiting` here
    /// counts, so the members of one Space can never fill the pending
    /// window without work; and none does once the members of all shared
    /// Spaces hold [`SPACE_REQUEST_TOTAL`], or [`SPACE_REQUEST_WINDOW`]
    /// requests wait in all (F3). A Space whose governance cannot be read counts
    /// as not shared. It reads each known Space's governance, so a caller
    /// asks only when the answer can change its verdict.
    pub(crate) fn shares_space_with_room(
        &self,
        local: AccountId,
        peer: AccountId,
        waiting: &BTreeSet<AccountId>,
        now_ms: u64,
    ) -> bool {
        if !space_path_has_room(waiting.len(), 0) {
            return false;
        }
        let Ok(room_ids) = self.app.store().room_scoped_known_rooms() else {
            return false;
        };
        let mut space_waiting = BTreeSet::new();
        let mut admits = false;
        for room_id in room_ids {
            let Ok(state) = governance::state(&self.app, room_id) else {
                continue;
            };
            if !state.is_member(local) {
                continue;
            }
            space_waiting.extend(
                waiting
                    .iter()
                    .copied()
                    .filter(|account| state.is_member(*account)),
            );
            admits |= state.is_member(peer)
                && !on_newcomer_probation(&state, peer, now_ms)
                && space_has_request_room(waiting, |account| state.is_member(account));
        }
        admits && space_path_has_room(waiting.len(), space_waiting.len())
    }

    /// Backlog item 7h: whether the local account may send a friend request
    /// from `room_id` to its member `account_id`: not while it is a newcomer
    /// on probation there ([`on_newcomer_probation`]) and they are not
    /// friends yet, the same rule as for DMs. An account view that cannot be
    /// read then counts as not friends.
    pub(crate) fn may_request_member(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !on_newcomer_probation(&state, local_account_id, now_ms) {
            return Ok(true);
        }
        Ok(self
            .app
            .action_projection(local_account_id)
            .is_ok_and(|(view, _)| {
                let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
                contacts
                    .binary_search_by_key(&account_id, |contact| contact.peer_account)
                    .is_ok_and(|index| {
                        contacts[index].state == hub_core::wire::ContactState::ACCEPTED
                    })
            }))
    }

    /// P-PRESENCE-SCALE section 3: asks the Space's sessions for the cards
    /// of `accounts` -- the rows the member list shows -- newer than those
    /// this device holds (see `member_profiles`' module doc). The local
    /// account, accounts that are no current members, repeats and accounts
    /// asked for in the last minute are left out, and at most
    /// [`ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED`] asked. Cards arrive
    /// later; the member list is invalidated as they are stored.
    pub fn request_member_cards(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<(), ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, local_account_id)?;
        let candidates: BTreeSet<AccountId> = accounts
            .iter()
            .copied()
            .filter(|account_id| *account_id != local_account_id && state.is_member(*account_id))
            .collect();
        let profiles = self.app.scoped_room_runtime.member_profiles();
        let asked = profiles.to_ask(
            room_id,
            candidates
                .into_iter()
                .take(ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED)
                .collect(),
            Instant::now(),
        );
        if asked.is_empty() {
            return Ok(());
        }
        let wanted: Vec<RoomScopedWantedCard> = profiles.with_held(&self.app, room_id, |names| {
            asked
                .iter()
                .map(|account_id| RoomScopedWantedCard {
                    account_id: *account_id,
                    held_manifest_generation: names
                        .by_account
                        .get(account_id)
                        .map_or(0, |name| name.manifest_generation),
                    held_revision: names
                        .by_account
                        .get(account_id)
                        .map_or(0, |name| name.profile_revision),
                    held_invite_sealed_at_ms: names
                        .by_account
                        .get(account_id)
                        .and_then(|name| name.invite)
                        .map_or(0, |invite| invite.sealed_at_ms),
                })
                .collect()
        });
        let topic = derive_room_scope_id(&authoring::space_scope(room_id))?;
        let frame = profile_frame(RoomScopedFrameKind::MemberCardsRequest {
            topic,
            wanted: RoomScopedWantedCards::new(wanted)?,
        });
        let queues = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .session_queues(room_id, &topic, None, None);
        for (_, queue) in queues.into_iter().take(CARD_REQUEST_PEERS) {
            send_frames(&queue, vec![frame.clone()]);
        }
        Ok(())
    }

    /// P-PRESENCE-SCALE section 3: the photo `account_id`, a current member
    /// of `room_id`, shows there, read from this device's content store and
    /// checked against the hash its card names: the local account's own
    /// from its profile. Refused with [`ScopedRoomError::NotSpaceMember`]
    /// when the local account is no member of the Space.
    pub async fn member_photo(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<ScopedMemberPhoto, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        if account_id == local_account_id {
            let state = governance::state(&self.app, room_id)?;
            authoring::require_space_member(&state, room_id, local_account_id)?;
            return Ok(local_photo(&self.app, local_account_id)
                .map_or(ScopedMemberPhoto::None, |(avatar, _)| {
                    ScopedMemberPhoto::Photo(avatar)
                }));
        }
        let Some(reference) = self.member_photo_reference(room_id, account_id)? else {
            return Ok(ScopedMemberPhoto::None);
        };
        if !reference.available {
            return Ok(ScopedMemberPhoto::NotDownloaded);
        }
        let photo = reference.photo;
        let (stored, reader) = blobs.open_verified_ciphertext(photo.hash).await?;
        let bytes = u64::from(photo.bytes);
        if stored.hash != photo.hash || stored.ciphertext_size != bytes {
            return Ok(ScopedMemberPhoto::NotDownloaded);
        }
        let mut encoded = Vec::with_capacity(usize::try_from(photo.bytes).unwrap_or(0));
        reader.take(bytes + 1).read_to_end(&mut encoded).await?;
        if encoded.len() as u64 != bytes || inspect_small_avatar(&encoded).is_err() {
            return Ok(ScopedMemberPhoto::None);
        }
        Ok(ProfileSmallAvatar::new(encoded)
            .map_or(ScopedMemberPhoto::None, ScopedMemberPhoto::Photo))
    }

    /// The photo the current member `account_id` of `room_id` shows there
    /// (see `member_profiles`' module doc's "Photos"), for a fetch: `None`
    /// when its card names none, or this device holds no card of it.
    /// Refused with [`ScopedRoomError::NotSpaceMember`] when the local
    /// account is no member of the Space.
    pub(crate) fn member_photo_reference(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<ScopedMemberPhotoReference>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, local_account_id)?;
        if !state.is_member(account_id) {
            return Ok(None);
        }
        let photo = if account_id == local_account_id {
            local_photo(&self.app, local_account_id).map(|(_, photo)| photo)
        } else {
            self.app
                .scoped_room_runtime
                .member_profiles()
                .with_held(&self.app, room_id, |names| {
                    names
                        .by_account
                        .get(&account_id)
                        .and_then(|name| name.photo)
                })
        };
        let Some(photo) = photo else {
            return Ok(None);
        };
        let content_id = derive_member_photo_content_id(account_id, &photo);
        Ok(Some(ScopedMemberPhotoReference {
            photo,
            content_id,
            available: custodies(&self.app, photo.hash, content_id)?,
        }))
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
            self.announce_member_profile_in(room_id, device);
        }
    }

    /// Share the current signed profile with sessions reading this Space.
    pub fn announce_member_profile_in(&self, room_id: RoomId, device: &DeviceKeyBundle) {
        let Ok(topic) = derive_room_scope_id(&authoring::space_scope(room_id)) else {
            return;
        };
        let queues = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .session_queues(room_id, &topic, None, None);
        if queues.is_empty() {
            return;
        }
        let Some(card) = local_card(&self.app, room_id, device) else {
            return;
        };
        for (_, queue) in queues {
            send_frames(&queue, card_frames(topic, vec![card.clone()]));
        }
    }
}

/// P-PRESENCE-SCALE section 3: keeps the local account's current photo in
/// `blobs` under its content id, so this device serves it (see the module
/// doc's "Photos"), unless it is kept already, and releases every older photo
/// of the account this device keeps.
pub(crate) async fn custody_own_member_photo(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
) -> Result<(), ScopedRoomError> {
    let account_id = app.scoped_room_runtime.local_account_id(app.store())?;
    let current = local_photo(app, account_id);
    if let Some((avatar, photo)) = &current {
        keep_own_member_photo(app, blobs, account_id, avatar, *photo).await?;
    }
    // A profile that cannot be read now releases nothing.
    if app.profile_avatar(account_id).is_err() {
        return Ok(());
    }
    let current = current.map(|(_, photo)| photo.hash);
    crate::run_store_work(|| release_own_old_member_photos(app, account_id, current))
}

async fn keep_own_member_photo(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    account_id: AccountId,
    avatar: &ProfileSmallAvatar,
    photo: MemberPhoto,
) -> Result<(), ScopedRoomError> {
    let content_id = derive_member_photo_content_id(account_id, &photo);
    if custodies(app, photo.hash, content_id)? {
        return Ok(());
    }
    let mut staging = tempfile::NamedTempFile::new_in(app.data_dir())?;
    staging.write_all(avatar.as_slice())?;
    staging.flush()?;
    let bytes = u64::from(photo.bytes);
    let key = PhysicalBlobKey::from_bytes(*photo.hash.as_bytes());
    // Test 0.0.1 #27: as a Space avatar's set does, the physical-blob
    // barrier is held from the import until the owner is committed. Naming
    // the pin wakes content reconciliation, which records a held blob with
    // no owner as an unowned orphan stamped with its own clock; an owner
    // stamped earlier than that is refused as a time regression. The clock
    // is read under the barrier, after any orphan admitted before it.
    let blob_operation = app.acquire_physical_blob_operation().await;
    let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
    blobs
        .import_pinned_scoped_attachment_ciphertext(staging.path(), content_id, photo.hash, bytes)
        .await?;
    #[cfg(test)]
    crate::custody_hook::run(app, key, bytes);
    app.store().physical_blobs().add_owner(
        key,
        bytes,
        PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
        },
        now_ms,
    )?;
    drop(blob_operation);
    Ok(())
}

/// Owner decision 2026-10-24: releases every photo of the local account
/// `account_id` this device keeps but `current`, the one its profile shows.
/// A blob is one of its photos when the content id of a Space owner of it is
/// the one [`derive_member_photo_content_id`] names for the account and the
/// blob's hash. One read of what this device holds, on a profile change.
fn release_own_old_member_photos(
    app: &HubApp,
    account_id: AccountId,
    current: Option<CiphertextBlobHash>,
) -> Result<(), ScopedRoomError> {
    let Some(now_ms) = presence_now_ms() else {
        return Ok(());
    };
    let mut removals = Vec::new();
    for custody in app.store().physical_blobs().custody()? {
        let hash = CiphertextBlobHash::from_bytes(*custody.record.key.as_bytes());
        if Some(hash) == current {
            continue;
        }
        let Ok(bytes) = u32::try_from(custody.record.exact_bytes) else {
            continue;
        };
        let content_id = derive_member_photo_content_id(account_id, &MemberPhoto { hash, bytes });
        let owners: Vec<_> = custody
            .owners
            .into_iter()
            .filter(|owner| {
                matches!(
                    owner,
                    PhysicalBlobOwnerKind::ScopedAttachment(owned)
                        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned)
                        if *owned == content_id
                )
            })
            .map(|kind| PhysicalBlobOwner { kind })
            .collect();
        if !owners.is_empty() {
            removals.push(PhysicalBlobOwnerRemoval {
                key: custody.record.key,
                exact_bytes: custody.record.exact_bytes,
                owners,
                now_ms,
            });
        }
    }
    remove_photo_owners(app, &removals);
    Ok(())
}

/// Owner decision 2026-10-24: releases this device's fetched copy of each of
/// `photos` and `commands` -- a member's photo or bot command list that a
/// newer card of it, the cache's eviction or the removal of its card left
/// unnamed in one Space -- unless a stored card of that member in any Space
/// still names it. Only the copy goes
/// (`PhysicalBlobOwnerKind::ScopedAttachmentCopy`); a mirrored Space's
/// files stay. The blob then waits for the content collection, as a copy the
/// cache settings release does. Best effort: a blob kept by mistake is still
/// a copy those settings bound.
fn release_member_blobs(
    app: &HubApp,
    photos: Vec<(AccountId, MemberPhoto)>,
    commands: Vec<(AccountId, BotCommandsRef)>,
) {
    if photos.is_empty() && commands.is_empty() {
        return;
    }
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let still_named = |named: Result<bool, hub_store::RoomScopedMemberProfileError>| {
        named.unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "scoped member profiles: a member blob's cards were not read"
            );
            true
        })
    };
    let copy =
        |hash: CiphertextBlobHash, bytes: u32, content_id: ContentId| PhysicalBlobOwnerRemoval {
            key: PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            exact_bytes: u64::from(bytes),
            owners: vec![PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
            }],
            now_ms,
        };
    let photos: BTreeSet<_> = photos
        .into_iter()
        .map(|(account_id, photo)| (account_id, photo.hash, photo.bytes))
        .collect();
    let commands: BTreeSet<_> = commands
        .into_iter()
        .map(|(account_id, commands)| (account_id, commands.hash, commands.bytes))
        .collect();
    let mut removals = Vec::new();
    for (account_id, hash, bytes) in photos {
        if !still_named(app.store().room_scoped_member_photo_named(account_id, hash)) {
            let content_id =
                derive_member_photo_content_id(account_id, &MemberPhoto { hash, bytes });
            removals.push(copy(hash, bytes, content_id));
        }
    }
    for (account_id, hash, bytes) in commands {
        if !still_named(
            app.store()
                .room_scoped_member_commands_named(account_id, hash),
        ) {
            let content_id =
                derive_bot_commands_content_id(account_id, &BotCommandsRef { hash, bytes });
            removals.push(copy(hash, bytes, content_id));
        }
    }
    remove_photo_owners(app, &removals);
}

/// `removals` in one transaction, else one at a time, best effort.
pub(super) fn remove_photo_owners(app: &HubApp, removals: &[PhysicalBlobOwnerRemoval]) {
    let physical_blobs = app.store().physical_blobs();
    if removals.is_empty() || physical_blobs.remove_owners(removals).is_ok() {
        return;
    }
    for removal in removals {
        if let Err(error) = physical_blobs.remove_owners(std::slice::from_ref(removal)) {
            tracing::debug!(
                ?error,
                "scoped member profiles: an old photo was not released"
            );
        }
    }
}

/// P-PRESENCE-SCALE section 3: the photo whose hash `origin_operation_id`
/// carries, for a permit `peer_account_id` asks of in `room_id` (see the
/// module doc's "Photos"): its content id, hash and length when the peer
/// and the photo's member are current members, the member's card in the
/// Space -- or the local account's profile -- names it, and this device
/// holds it; `None` otherwise.
pub(super) fn member_photo_permit(
    app: &HubApp,
    room_id: RoomId,
    peer_account_id: AccountId,
    origin_operation_id: RoomOperationId,
    state: &GovernanceState,
) -> Result<Option<(ContentId, MemberPhoto)>, ScopedRoomError> {
    if !state.is_member(peer_account_id) {
        return Ok(None);
    }
    let hash = CiphertextBlobHash::from_bytes(*origin_operation_id.as_bytes());
    let mut owners: Vec<(AccountId, MemberPhoto)> = app
        .scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names
                .by_photo
                .get(&hash)
                .into_iter()
                .flatten()
                .filter_map(|account_id| {
                    let photo = names.by_account.get(account_id)?.photo?;
                    Some((*account_id, photo))
                })
                .collect()
        });
    if let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store())
        && let Some((_, photo)) = local_photo(app, local_account_id)
        && photo.hash == hash
    {
        owners.push((local_account_id, photo));
    }
    for (account_id, photo) in owners {
        if !state.is_member(account_id) {
            continue;
        }
        let content_id = derive_member_photo_content_id(account_id, &photo);
        if custodies(app, photo.hash, content_id)? {
            return Ok(Some((content_id, photo)));
        }
    }
    Ok(None)
}

/// Whether this device holds the blob `hash` under `content_id`, as its own
/// or a fetched copy.
pub(super) fn custodies(
    app: &HubApp,
    hash: CiphertextBlobHash,
    content_id: ContentId,
) -> Result<bool, ScopedRoomError> {
    let owners = app.store().physical_blobs().owners(
        PhysicalBlobKey::from_bytes(*hash.as_bytes()),
        MAX_PHYSICAL_BLOB_OWNERS,
    )?;
    Ok(owners.into_iter().any(|owner| {
        matches!(
            owner.kind,
            PhysicalBlobOwnerKind::ScopedAttachment(owned)
                | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned)
                | PhysicalBlobOwnerKind::ScopedAttachmentMirror(owned)
                if owned == content_id
        )
    }))
}

/// Names only the requested accounts, from the shared card cache; local profile wins.
pub(super) fn member_display_names(
    app: &HubApp,
    room_id: RoomId,
    state: &GovernanceState,
    local_account_id: AccountId,
    accounts: impl IntoIterator<Item = AccountId>,
) -> BTreeMap<AccountId, String> {
    let wanted: BTreeSet<_> = accounts.into_iter().collect();
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let mut names = app
        .scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |held| {
            wanted
                .iter()
                .filter(|account| state.is_member(**account))
                .filter_map(|account| {
                    held.by_account
                        .get(account)
                        .map(|name| (*account, name.display_name.clone()))
                })
                .collect::<BTreeMap<_, _>>()
        });
    if wanted.contains(&local_account_id)
        && let Some(profile) = local_profile(app, local_account_id)
    {
        names.insert(local_account_id, profile.display_name.as_str().to_owned());
    }
    // External findings 5, B14: the Space's word filter masks names in its views as it masks
    // text; the signed profile is never changed.
    if !state.word_filter_versions().is_empty() {
        for name in names.values_mut() {
            *name = super::word_filter::masked_text(app, state, name);
        }
    }
    names
}

pub(super) fn member_display_name(
    app: &HubApp,
    room: RoomId,
    state: &GovernanceState,
    local: AccountId,
    account: AccountId,
) -> Option<String> {
    member_display_names(app, room, state, local, [account]).remove(&account)
}

/// What a member list says of a member's profile photo without reading it
/// (test round 1, T9): the profile revision of the card this device holds of
/// it, and whether that card names a photo. A view keys its read of the
/// photo (`ScopedRoomUseCases::member_photo`) by the revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PhotoMark {
    pub(super) profile_revision: u64,
    pub(super) has_avatar: bool,
    /// R4-C-02: the photo's hash, which tells two photos of one revision apart.
    pub(super) photo_hash: Option<[u8; 32]>,
    /// The card declares the account automated (a bot).
    pub(super) automated: bool,
    /// The card declares the bot AI-operated (docs/design/bot-mcp.md 5.8).
    pub(super) ai_operated: bool,
}

/// What a member list shows of the current member `account_id` of
/// `room_id`: its display name and [`PhotoMark`] -- the local account's from
/// its own profile, another member's from its names row -- `None` while
/// this device holds no card of it.
pub(super) fn member_name(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
    local_account_id: AccountId,
) -> Option<(String, PhotoMark)> {
    if account_id == local_account_id {
        let profile = current_local_profile(app, local_account_id)?;
        let reference = app
            .profile_avatar_reference_for_operation(local_account_id, profile.operation_id)
            .ok()
            .flatten()?;
        let automated = app
            .profile_automated(local_account_id, profile.operation_id)
            .ok()
            .flatten()
            .unwrap_or(false);
        let ai_operated = app
            .profile_ai_operated(local_account_id, profile.operation_id)
            .ok()
            .flatten()
            .unwrap_or(false);
        return Some((
            profile.display_name.as_str().to_owned(),
            PhotoMark {
                profile_revision: profile.revision,
                has_avatar: reference.is_some(),
                photo_hash: reference.map(|reference| reference.hash.into_bytes()),
                automated,
                ai_operated: automated && ai_operated,
            },
        ));
    }
    app.scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names.by_account.get(&account_id).map(|name| {
                (
                    name.display_name.clone(),
                    PhotoMark {
                        profile_revision: name.profile_revision,
                        has_avatar: name.photo.is_some(),
                        photo_hash: name.photo.map(|photo| photo.hash.into_bytes()),
                        automated: name.automated,
                        ai_operated: name.ai_operated,
                    },
                )
            })
        })
}

/// Whether the local account's own profile declares it automated (a bot).
pub(crate) fn local_automated(app: &HubApp, local_account_id: AccountId) -> bool {
    current_local_profile(app, local_account_id).is_some_and(|profile| {
        app.profile_automated(local_account_id, profile.operation_id)
            .ok()
            .flatten()
            .unwrap_or(false)
    })
}

/// Whether `account_id`'s card in `room_id` declares it automated (a bot), as this device holds
/// it; the local account by its own profile.
pub(crate) fn member_automated(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
    local_account_id: AccountId,
) -> bool {
    member_name(app, room_id, account_id, local_account_id).is_some_and(|(_, mark)| mark.automated)
}

/// How many current members of `room_id` (by `state`) declare themselves
/// automated (bots): the local account by its own profile, the others by the
/// cards this device holds. It reads the few flagged rows, never every member.
pub(super) fn member_bot_count(
    app: &HubApp,
    room_id: RoomId,
    state: &GovernanceState,
    local_account_id: AccountId,
) -> usize {
    let others = app
        .scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names
                .automated
                .iter()
                .filter(|account| **account != local_account_id && state.is_member(**account))
                .count()
        });
    let local = current_local_profile(app, local_account_id).is_some_and(|profile| {
        app.profile_automated(local_account_id, profile.operation_id)
            .ok()
            .flatten()
            .unwrap_or(false)
    });
    others + usize::from(local)
}

/// The command list `account_id`'s card in `room_id` names; `None` without one, or while this
/// device holds no card of it.
pub(super) fn held_commands(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
) -> Option<hub_core::bot_commands::BotCommandsRef> {
    app.scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names
                .by_account
                .get(&account_id)
                .and_then(|name| name.commands)
        })
}

/// The accounts whose card in `room_id` names the command list `hash`, with their reference.
pub(super) fn holders_of_commands(
    app: &HubApp,
    room_id: RoomId,
    hash: CiphertextBlobHash,
) -> Vec<(AccountId, hub_core::bot_commands::BotCommandsRef)> {
    app.scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names
                .by_commands
                .get(&hash)
                .into_iter()
                .flatten()
                .filter_map(|account_id| {
                    Some((*account_id, names.by_account.get(account_id)?.commands?))
                })
                .collect()
        })
}

/// #52: [`HeldNames::search`] over `room_id`'s names rows: `query` is
/// lowercased already.
pub(super) fn member_name_search(
    app: &HubApp,
    room_id: RoomId,
    query: &str,
    after: Option<&(String, AccountId)>,
    limit: usize,
    budget: usize,
) -> NameSearch {
    app.scoped_room_runtime
        .member_profiles()
        .with_held(app, room_id, |names| {
            names.search(query, after, limit, budget)
        })
}

/// #52: the local account's own name, as [`member_name`] names it.
pub(super) fn local_member_name(app: &HubApp, local_account_id: AccountId) -> Option<String> {
    local_profile(app, local_account_id).map(|profile| profile.display_name.as_str().to_owned())
}

/// Drops the stored cards of `room_id`'s accounts that are no members of
/// `state` any more (see the module doc's "Removal").
pub(super) fn drop_lost(app: &HubApp, room_id: RoomId, state: &GovernanceState) {
    let profiles = app.scoped_room_runtime.member_profiles();
    #[allow(clippy::type_complexity)]
    let (lost, photos, commands): (Vec<AccountId>, Vec<_>, Vec<_>) =
        profiles.with_held(app, room_id, |names| {
            let lost: Vec<_> = names
                .by_account
                .values()
                .filter(|name| !state.is_member(name.account_id))
                .collect();
            let photos = lost
                .iter()
                .filter_map(|name| Some((name.account_id, name.photo?)))
                .collect();
            let commands = lost
                .iter()
                .filter_map(|name| Some((name.account_id, name.commands?)))
                .collect();
            (
                lost.iter().map(|name| name.account_id).collect(),
                photos,
                commands,
            )
        });
    if lost.is_empty() {
        return;
    }
    match app
        .store()
        .delete_room_scoped_member_profiles(room_id, &lost)
    {
        Ok(_) => {
            profiles.note_dropped(room_id, &lost);
            release_member_blobs(app, photos, commands);
        }
        Err(error) => {
            tracing::debug!(
                ?error,
                "scoped member profiles: dropping removed members failed"
            );
            profiles.forget_room(room_id);
        }
    }
}

/// Drops every stored card of `room_id`, which the local account left or was
/// removed from (see the module doc's "Removal").
pub(super) fn clear(app: &HubApp, room_id: RoomId) {
    let names = app
        .store()
        .room_scoped_member_names(room_id)
        .unwrap_or_default();
    let photos: Vec<_> = names
        .iter()
        .filter_map(|name| Some((name.account_id, name.photo?)))
        .collect();
    let commands: Vec<_> = names
        .iter()
        .filter_map(|name| Some((name.account_id, name.commands?)))
        .collect();
    match app.store().clear_room_scoped_member_profiles(room_id) {
        Ok(_) => release_member_blobs(app, photos, commands),
        Err(error) => tracing::debug!(
            ?error,
            "scoped member profiles: clearing a left Space failed"
        ),
    }
    app.scoped_room_runtime
        .member_profiles()
        .forget_room(room_id);
}

/// This device's card for `room_id` (see the module doc's "This device's
/// card"); `None` without a profile, a clock or an authority, or when the
/// profile's name makes no valid card. A photo that is no small avatar -- a
/// sibling device's of another build, say -- is left out, not the card.
pub(super) fn local_card(
    app: &Arc<HubApp>,
    room_id: RoomId,
    device: &DeviceKeyBundle,
) -> Option<RoomMemberProfileCard> {
    let now_ms = presence_now_ms()?;
    let account_id = app.scoped_room_runtime.local_account_id(app.store()).ok()?;
    let profile = current_local_profile(app, account_id)?;
    // Advertise the signed reference even while this sibling is fetching its bytes. A missing
    // local blob must not announce a transient photo removal at the same profile revision.
    let photo = match app
        .profile_avatar_reference_for_operation(account_id, profile.operation_id)
        .ok()
        .flatten()
    {
        Some(Some(reference)) => Some(MemberPhoto {
            hash: hub_core::ids::CiphertextBlobHash::from_bytes(reference.hash.into_bytes()),
            bytes: u32::try_from(reference.bytes).ok()?,
        }),
        Some(None) => None,
        None => return None,
    };
    // The account profile's own flag: one source, every Space's card says the same.
    let automated = app
        .profile_automated(account_id, profile.operation_id)
        .ok()
        .flatten()?;
    let commands = app
        .profile_commands(account_id, profile.operation_id)
        .ok()
        .flatten()?;
    let ai_operated = app
        .profile_ai_operated(account_id, profile.operation_id)
        .ok()
        .flatten()?;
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
        ext: MemberCardExt {
            photo,
            // Owner decision 2026-11-14 (#150): when the account takes no
            // friend requests from members of its Spaces, the card carries no
            // code at all rather than showing the setting.
            invite: app
                .friend_request_sources()
                .from_spaces
                .then(|| app.short_codes().current_member_invite().ok().flatten())
                .flatten(),
            automated: automated.then_some(true),
            commands,
            ai_operated: (automated && ai_operated).then_some(true),
            ..MemberCardExt::default()
        },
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

/// The local account `account_id`'s photo, when its profile shows one that
/// is a small avatar: its bytes and what a card names of it.
fn local_photo(app: &HubApp, account_id: AccountId) -> Option<(ProfileSmallAvatar, MemberPhoto)> {
    let avatar = app.profile_avatar(account_id).ok().flatten()?;
    let photo = MemberPhoto::of(avatar.as_slice())?;
    Some((avatar, photo))
}

/// The local account's current profile, kept by this app's member profile
/// exchange (see [`ScopedMemberProfiles::local_profile`]).
pub(super) fn local_profile(app: &HubApp, account_id: AccountId) -> Option<ProfileView> {
    app.scoped_room_runtime
        .member_profiles()
        .local_profile(app, account_id)
}

/// [`local_profile`] for a reader of its signed facts (automated, AI-operated, commands, photo):
/// when the account moved past the kept revision -- the AI badge, the command list, any write
/// whose announce pass has not run yet -- the facts of the kept revision read as unknown, and
/// a bot would pass for a person (rank 77: `scoped_not_a_bot` right after `bot mcp enable`).
/// The kept profile is then dropped and the current one read, and kept.
fn current_local_profile(app: &HubApp, account_id: AccountId) -> Option<ProfileView> {
    let profiles = app.scoped_room_runtime.member_profiles();
    let kept = profiles.local_profile(app, account_id)?;
    if matches!(
        app.profile_automated(account_id, kept.operation_id),
        Ok(None)
    ) {
        profiles.forget_local_profile();
        return profiles.local_profile(app, account_id);
    }
    Some(kept)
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

/// `cards` as `MemberProfiles` frames on `topic`: in account order, one card
/// per account, [`ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS`] per frame.
pub(super) fn card_frames(
    topic: RoomScopeId,
    mut cards: Vec<RoomMemberProfileCard>,
) -> Vec<RoomScopedFrame> {
    cards.sort_by_key(|card| card.unsigned.account_id);
    cards.dedup_by_key(|card| card.unsigned.account_id);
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

#[cfg(test)]
mod tests {
    //! The request book on its own: which accounts a card request asks for,
    //! on a hand-moved monotonic clock.

    use super::*;

    const ROOM: RoomId = RoomId::from_bytes([3; 32]);

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn an_account_asked_for_is_not_asked_again_within_the_interval() {
        let profiles = ScopedMemberProfiles::default();
        let now = Instant::now();
        assert_eq!(
            profiles.to_ask(ROOM, vec![account(1), account(2)], now),
            vec![account(1), account(2)]
        );
        let later = now + CARD_REQUEST_INTERVAL - Duration::from_secs(1);
        assert_eq!(
            profiles.to_ask(ROOM, vec![account(1), account(3)], later),
            vec![account(3)]
        );
        assert!(profiles.was_asked(ROOM, account(1), later));
        let after = now + CARD_REQUEST_INTERVAL;
        assert!(!profiles.was_asked(ROOM, account(1), after));
        assert_eq!(
            profiles.to_ask(ROOM, vec![account(1)], after),
            vec![account(1)]
        );
        let other_room = RoomId::from_bytes([4; 32]);
        assert_eq!(
            profiles.to_ask(other_room, vec![account(1)], after),
            vec![account(1)]
        );
    }

    #[test]
    fn held_names_index_photos_by_hash_and_follow_replacements() {
        let mut names = HeldNames::default();
        let photo = MemberPhoto::of(b"photo").unwrap();
        let row = |account_id, photo| RoomScopedMemberName {
            account_id,
            manifest_generation: 1,
            profile_revision: 1,
            display_name: "name".to_owned(),
            photo,
            invite: None,
            automated: false,
            ai_operated: false,
            commands: None,
        };
        names.insert(row(account(1), Some(photo)));
        names.insert(row(account(2), Some(photo)));
        assert_eq!(names.by_photo[&photo.hash].len(), 2);
        names.insert(row(account(1), None));
        assert_eq!(names.by_photo[&photo.hash], BTreeSet::from([account(2)]));
        names.remove(account(2));
        assert!(names.by_photo.is_empty());
        assert_eq!(names.by_account.len(), 1);
    }

    /// #52: a name is found from each of its word starts, once per account
    /// at its first matching word, a bounded page at a time; a renamed or
    /// removed member leaves its old words.
    #[test]
    fn held_names_search_by_word_start_in_bounded_pages() {
        let mut names = HeldNames::default();
        let row = |byte, name: &str| RoomScopedMemberName {
            account_id: account(byte),
            manifest_generation: 1,
            profile_revision: 1,
            display_name: name.to_owned(),
            photo: None,
            invite: None,
            automated: false,
            ai_operated: false,
            commands: None,
        };
        names.insert(row(1, "Caner MacBook"));
        names.insert(row(2, "Mac Mac"));
        names.insert(row(3, "Macy"));
        names.insert(row(4, "Ada"));
        assert_eq!(
            name_words("  Caner-MacBook 2 "),
            vec!["caner-macbook 2", "macbook 2", "2"]
        );
        let all = names.search("mac", None, 10, 40);
        assert_eq!(all.accounts, vec![account(2), account(1), account(3)]);
        assert!(all.next.is_none());
        assert_eq!(
            names.search("caner mac", None, 10, 40).accounts,
            vec![account(1)]
        );

        let first = names.search("mac", None, 2, 40);
        assert_eq!(first.accounts, vec![account(2), account(1)]);
        let second = names.search("mac", first.next.as_ref(), 2, 40);
        assert_eq!(second.accounts, vec![account(3)]);
        assert!(second.next.is_none());
        // The first row read is "Mac Mac"'s second word, which counts at
        // its first.
        let bounded = names.search("mac", None, 10, 2);
        assert_eq!(bounded.accounts, vec![account(2)]);
        assert!(bounded.next.is_some());

        names.insert(row(3, "Zed"));
        names.remove(account(2));
        assert_eq!(names.search("mac", None, 10, 40).accounts, vec![account(1)]);
        assert_eq!(names.search("ze", None, 10, 40).accounts, vec![account(3)]);
        assert_eq!(names.by_word.as_ref().map_or(0, BTreeSet::len), 4);
    }
    /// S10/B11: the timer check drops a word index no search used for
    /// [`WORD_INDEX_IDLE`], without waiting for the next name change.
    #[test]
    fn an_idle_word_index_is_dropped_on_the_timer_check() {
        let profiles = ScopedMemberProfiles::default();
        let room_id = RoomId::from_bytes([7; 32]);
        {
            let mut held = profiles.held.lock().unwrap();
            let mut names = HeldNames::default();
            names.insert(RoomScopedMemberName {
                account_id: account(1),
                manifest_generation: 1,
                profile_revision: 1,
                display_name: "Caner".to_owned(),
                photo: None,
                invite: None,
                automated: false,
                ai_operated: false,
                commands: None,
            });
            names.search("can", None, 10, 40);
            assert!(names.by_word.is_some(), "the search built the index");
            held.insert(room_id, names);
        }
        profiles.expire_idle_word_index(room_id);
        assert!(
            profiles.held.lock().unwrap()[&room_id].by_word.is_some(),
            "a recently used index stays"
        );
        profiles
            .held
            .lock()
            .unwrap()
            .get_mut(&room_id)
            .unwrap()
            .searched = Some(std::time::Instant::now() - WORD_INDEX_IDLE);
        profiles.expire_idle_word_index(room_id);
        assert!(
            profiles.held.lock().unwrap()[&room_id].by_word.is_none(),
            "an idle index is dropped by the timer check"
        );
    }

    #[test]
    fn member_names_fold_diacritics_turkish_i_and_combining_marks() {
        for (name, query) in [
            ("Aydın", "aydin"),
            ("İlker", "ilker"),
            ("I\u{307}lker", "İLK"),
            ("José Éclair", "eclair"),
        ] {
            assert!(name_match(name, query).is_some(), "{name} / {query}");
        }
        let mut names = HeldNames::default();
        names.insert(RoomScopedMemberName {
            account_id: account(1),
            manifest_generation: 1,
            profile_revision: 1,
            display_name: "Aydın İlker".into(),
            photo: None,
            invite: None,
            automated: false,
            ai_operated: false,
            commands: None,
        });
        assert_eq!(names.search("AYDIN", None, 1, 4).accounts, vec![account(1)]);
        assert_eq!(names.search("İLK", None, 1, 4).accounts, vec![account(1)]);
        names.remove(account(1));
        assert!(names.search("aydin", None, 1, 4).accounts.is_empty());
    }

    /// A card of `account` in `room` naming `photo`, its signature unchecked
    /// by the store.
    fn photo_card(
        room: u8,
        account: u8,
        revision: u64,
        photo: Option<MemberPhoto>,
    ) -> RoomMemberProfileCard {
        use hub_core::{
            domain::ProfileDisplayName,
            ids::{DeviceId, ManifestId},
            wire::{Ed25519PublicKey, Ed25519Signature},
        };
        RoomMemberProfileCard {
            version: WireVersion::new(),
            unsigned: RoomMemberProfileCardUnsigned {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([room; 32]),
                account_id: AccountId::from_bytes([account; 32]),
                manifest_id: ManifestId::from_bytes([4; 32]),
                manifest_generation: 1,
                signer_device_id: DeviceId::from_bytes([5; 32]),
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([6; 32]),
                profile_revision: revision,
                display_name: ProfileDisplayName::new("Member".to_owned()).unwrap(),
                issued_at_ms: 1_790_000_000_000,
                ext: MemberCardExt {
                    photo,
                    ..Default::default()
                },
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        }
    }

    fn photo(byte: u8) -> MemberPhoto {
        MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([byte; 32]),
            bytes: 100,
        }
    }

    fn hold(app: &HubApp, photo: MemberPhoto, kind: PhysicalBlobOwnerKind) {
        app.store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*photo.hash.as_bytes()),
                u64::from(photo.bytes),
                PhysicalBlobOwner { kind },
                1_000,
            )
            .unwrap();
    }

    fn holds(app: &HubApp, photo: MemberPhoto, kind: PhysicalBlobOwnerKind) -> bool {
        app.store()
            .physical_blobs()
            .owners(
                PhysicalBlobKey::from_bytes(*photo.hash.as_bytes()),
                MAX_PHYSICAL_BLOB_OWNERS,
            )
            .unwrap()
            .iter()
            .any(|owner| owner.kind == kind)
    }

    fn put(app: &HubApp, card: &RoomMemberProfileCard) {
        let puts = app
            .store()
            .put_room_scoped_member_profiles(&[card])
            .unwrap();
        release_member_blobs(app, puts.replaced_photos, puts.replaced_commands);
    }

    /// Owner decision 2026-10-24: a replaced photo's copy goes once no card of
    /// its member in any Space names it; another member's copy of the same
    /// hash, and a mirror's, stay.
    #[tokio::test]
    async fn an_old_member_photo_is_released_and_a_shared_hash_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let copy_of = |account: u8, photo: MemberPhoto| {
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(derive_member_photo_content_id(
                AccountId::from_bytes([account; 32]),
                &photo,
            ))
        };
        let mirror_of = |account: u8, photo: MemberPhoto| {
            PhysicalBlobOwnerKind::ScopedAttachmentMirror(derive_member_photo_content_id(
                AccountId::from_bytes([account; 32]),
                &photo,
            ))
        };
        put(&app, &photo_card(1, 7, 1, Some(photo(1))));
        put(&app, &photo_card(2, 7, 1, Some(photo(1))));
        put(&app, &photo_card(1, 8, 1, Some(photo(1))));
        put(&app, &photo_card(1, 9, 1, Some(photo(3))));
        hold(&app, photo(1), copy_of(7, photo(1)));
        hold(&app, photo(1), copy_of(8, photo(1)));
        hold(&app, photo(3), copy_of(9, photo(3)));
        hold(&app, photo(3), mirror_of(9, photo(3)));

        put(&app, &photo_card(1, 7, 2, Some(photo(2))));
        assert!(
            holds(&app, photo(1), copy_of(7, photo(1))),
            "the member's card in Space 2 still names it"
        );
        put(&app, &photo_card(2, 7, 2, None));
        assert!(!holds(&app, photo(1), copy_of(7, photo(1))));
        assert!(
            holds(&app, photo(1), copy_of(8, photo(1))),
            "another member's photo of the same hash stays"
        );
        assert!(
            app.store()
                .physical_blobs()
                .is_held(PhysicalBlobKey::from_bytes(*photo(1).hash.as_bytes()))
                .unwrap()
        );

        // A newer card without a photo releases the old one too, but never a mirror's.
        put(&app, &photo_card(1, 9, 2, None));
        assert!(!holds(&app, photo(3), copy_of(9, photo(3))));
        assert!(holds(&app, photo(3), mirror_of(9, photo(3))));
    }

    /// A remote bot's fetched command list goes as its photo does: once a
    /// newer card names another list, and once its card is dropped, unless a
    /// card of it in another Space still names it.
    #[tokio::test]
    async fn an_old_bot_command_list_copy_is_released() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let list = |byte: u8| BotCommandsRef {
            hash: CiphertextBlobHash::from_bytes([byte; 32]),
            bytes: 100,
        };
        let card = |room: u8, revision: u64, commands: BotCommandsRef| {
            let mut card = photo_card(room, 7, revision, None);
            card.unsigned.ext.automated = Some(true);
            card.unsigned.ext.commands = Some(commands);
            card
        };
        let copy_of = |commands: BotCommandsRef| {
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(derive_bot_commands_content_id(
                AccountId::from_bytes([7; 32]),
                &commands,
            ))
        };
        // `hold` and `holds` key a blob by a photo's hash and length.
        let as_photo = |commands: BotCommandsRef| MemberPhoto {
            hash: commands.hash,
            bytes: commands.bytes,
        };
        put(&app, &card(1, 1, list(1)));
        put(&app, &card(2, 1, list(3)));
        hold(&app, as_photo(list(1)), copy_of(list(1)));
        hold(&app, as_photo(list(3)), copy_of(list(3)));

        put(&app, &card(1, 2, list(2)));
        assert!(
            !holds(&app, as_photo(list(1)), copy_of(list(1))),
            "a replaced list goes"
        );

        clear(&app, RoomId::from_bytes([2; 32]));
        assert!(
            !holds(&app, as_photo(list(3)), copy_of(list(3))),
            "a dropped card's list goes"
        );
    }

    /// Owner decision 2026-10-24: the local account keeps only the photo its
    /// profile shows; any other blob stays.
    #[tokio::test]
    async fn the_local_account_releases_its_own_old_photos() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let own = AccountId::from_bytes([7; 32]);
        let own_photo = |photo: MemberPhoto| {
            PhysicalBlobOwnerKind::ScopedAttachment(derive_member_photo_content_id(own, &photo))
        };
        hold(&app, photo(1), own_photo(photo(1)));
        hold(&app, photo(2), own_photo(photo(2)));
        hold(&app, photo(3), own_photo(photo(3)));
        let upload = PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes([4; 32]));
        hold(&app, photo(4), upload.clone());

        release_own_old_member_photos(&app, own, Some(photo(2).hash)).unwrap();
        assert!(!holds(&app, photo(1), own_photo(photo(1))));
        assert!(
            holds(&app, photo(2), own_photo(photo(2))),
            "the current photo stays"
        );
        assert!(!holds(&app, photo(3), own_photo(photo(3))));
        assert!(holds(&app, photo(4), upload), "an upload is no photo");

        release_own_old_member_photos(&app, own, None).unwrap();
        assert!(
            !holds(&app, photo(2), own_photo(photo(2))),
            "a removed photo goes"
        );
    }

    /// US-01: the members of one shared Space stop getting in without work once they hold 32
    /// of the requests waiting here (accounts outside it do not count), while a stranger's
    /// request -- what one from that Space then is -- is still let in by its work.
    #[test]
    fn space_membership_requests_stop_at_32_while_a_pow_request_is_still_admitted() {
        use crate::friend_request_policy::{FriendRequestSources, SourceVerdict};
        let members: BTreeSet<AccountId> = (0..40_u8)
            .map(|marker| AccountId::from_bytes([marker; 32]))
            .collect();
        let is_member = |account: AccountId| account.as_bytes()[0] < 40;
        let outsiders = (100..200_u8).map(|marker| AccountId::from_bytes([marker; 32]));
        let mut waiting: BTreeSet<AccountId> = outsiders.collect();
        for member in members.iter().take(SPACE_REQUEST_SHARE - 1) {
            waiting.insert(*member);
        }
        assert!(
            space_has_request_room(&waiting, is_member),
            "31 of the Space wait"
        );
        waiting.insert(*members.iter().nth(SPACE_REQUEST_SHARE).unwrap());
        assert!(
            !space_has_request_room(&waiting, is_member),
            "with 32 of the Space waiting, the next member does not come in through it"
        );
        assert!(space_path_has_room(63, 63));
        assert!(
            !space_path_has_room(64, SPACE_REQUEST_TOTAL),
            "64 from shared Spaces close the no-work path"
        );
        assert!(
            !space_path_has_room(SPACE_REQUEST_WINDOW, 0),
            "the last 32 slots of the window are only for work"
        );
        let sources = FriendRequestSources::default();
        assert_eq!(sources.verdict(true, 9), SourceVerdict::Admit);
        assert_eq!(
            sources.verdict(false, 9),
            SourceVerdict::NeedsWork(9),
            "past its Space's share, work still lets the request in"
        );
    }
}
