//! The Space's word filter and its review queue (test round 1, T34): a
//! signed Space rule every member's device enforces the same way, since the
//! sender's cannot be trusted.
//!
//! # The rule
//!
//! Members with `moderate_messages` (the owner and Admins hold it, and a
//! role can grant it) write it: `WORD_FILTER_SET` holds the settings -- the
//! built-in lists switched on (`presets`, never their words) and how many
//! days a held message waits -- and `WORD_FILTER_ENTRIES_SET` one page of at
//! most 100 of its at most 1,000 entries. Each is a governance subject of its
//! own, so the current rule is each subject's current record, and every
//! effective record is kept ([`hub_room::GovernanceState::word_filter_versions`]).
//! [`ScopedRoomUseCases::set_word_filter`] writes only the parts that
//! change; two moderators editing at once each win their own subjects.
//!
//! An entry matches a whole word, or a word's start (`salak*`), in the form
//! `normalize` gives a text (case, diacritics, leetspeak, confusables,
//! zero-width characters and repeated letters folded), and does one of:
//!
//! - **mask**: the matched text shows as `***` everywhere, for everyone, in
//!   every message, old ones too -- the current rule decides;
//! - **hold**: the revision's writer-chain governance anchor selects the rule,
//!   with bounded signed-time fallback (ADR 0060). Every reader uses the same
//!   signed position, including readers admitting historical content later;
//! - **block**: as hold, and an honest sender's client refuses to send the
//!   text, naming the entries ([`ScopedRoomError::WordFilterBlocked`]).
//!
//! An edit is judged as its own revision, so an approval names the revision
//! it approves and an edit after it is judged again.
//!
//! # Review
//!
//! `MESSAGE_APPROVED`, in the message's channel scope, approves one
//! revision for everyone; a moderator deletes one with the delete every
//! moderator already has. A held revision nobody approved is gone for
//! everyone, its author and the moderators too, once its time plus the
//! current rule's hold days has passed: the same moment on every device, up
//! to their clocks. [`ScopedRoomUseCases::held_messages`] lists what waits,
//! newest first.
//!
//! # Where it applies
//!
//! Admission stores content as it always does -- it never decrypts one and
//! governance never rejects stored content -- so the filter applies where a
//! device reads its own content: every message view
//! (`super::projection::ScopedRoomUseCases::open_scoped_message_view`)
//! masks its text and says whether it waits for review, and pages, single
//! views, pinned lists, search results and reply excerpts leave out what the
//! reader may not see. What a revision matched is computed once per revision
//! and rule and kept in memory ([`ScopedWordFilters`]), with the compiled
//! matchers; a Space without a word filter costs one check.
//!
//! A modified client can still read held content on its own device: every
//! member holds the channel's keys. The filter keeps honest devices from
//! showing it, which is what stops a flood reaching the room.

mod matcher;
mod normalize;
mod position;
mod presets;
#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
mod tests;

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    bounded::BoundedVec,
    channel_message_payload::{ChannelMessagePayloadExt, TextRef, valid_text_refs},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::{ALLOWED_CLOCK_SKEW_MS, ROOM_WORD_FILTER_PAGE_ENTRIES, ROOM_WORD_FILTER_PAGES},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomMessageApprovedAction, RoomScopedControlAction, RoomWordFilterAction,
        RoomWordFilterEntriesSetAction, RoomWordFilterEntry, RoomWordFilterMatch,
        RoomWordFilterPreset, RoomWordFilterSetAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{
    GovernanceState, GovernanceWordFilterPart, GovernanceWordFilterVersion, ScopedChannelHistory,
    ScopedRejectReason,
};

use self::{
    matcher::{FilterTerm, Matcher},
    normalize::Normalized,
};
use super::{
    ScopedMessageContent, ScopedMessageView, ScopedProjectionError, ScopedRoomError,
    ScopedRoomUseCases, authoring, carries_messages, channel_settings, governance, index,
    projection::{self, MessageBodyRead},
    text_refs::{ScopedTextReference, ShownRef, compose},
};
use crate::StateInvalidationScope;

/// The days a held message waits for review in a Space whose word filter
/// has no settings record yet.
pub const SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS: u8 = 7;

/// The most held messages one [`ScopedRoomUseCases::held_messages`] read
/// lists, newest first.
pub const MAX_SCOPED_HELD_MESSAGES: usize = 200;

/// Messages one review-queue read inspects in one channel at most, newest
/// first, inside the hold window.
const MAX_HELD_SCAN_PER_CHANNEL: usize = 2_000;

/// Messages one timeline read of the review queue takes.
const HELD_SCAN_PAGE: usize = 200;

const DAY_MS: u64 = 86_400_000;

/// Compiled matchers kept at most; all are dropped once more are needed.
const MAX_CACHED_MATCHERS: usize = 32;

/// Revision outcomes kept at most; all are dropped once more are needed.
const MAX_CACHED_OUTCOMES: usize = 16_384;

/// The Space's word filter as its members read it (see the module doc):
/// every current page's entries in page order, the built-in lists switched
/// on, the days a held message waits, and whether the local account holds
/// `moderate_messages`, which changing the filter and reviewing need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedWordFilter {
    pub entries: Vec<RoomWordFilterEntry>,
    pub presets: Vec<RoomWordFilterPreset>,
    pub hold_days: u8,
    pub can_moderate: bool,
}

/// The whole word filter [`ScopedRoomUseCases::set_word_filter`] makes
/// current: at most 1,000 entries, each list at most once, and 1 to 90 hold
/// days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedWordFilterRule {
    pub entries: Vec<RoomWordFilterEntry>,
    pub presets: Vec<RoomWordFilterPreset>,
    pub hold_days: u8,
}

/// Why a message waits for review (see the module doc): the revision held,
/// which an approval names; the entries that hold it, by label (`spam`,
/// `salak*`, or a built-in list's word); and when it is gone unless
/// approved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageReview {
    pub revision_operation_id: RoomOperationId,
    pub entries: Vec<String>,
    /// AutoMod's reasons (2026-11-27), beside the word-filter entries.
    pub reasons: Vec<super::automod::ScopedAutoModReason>,
    pub expires_at_ms: u64,
}

/// One message waiting for review, in its channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedHeldMessage {
    pub channel_id: RoomChannelId,
    pub message: ScopedMessageView,
}

/// What the word filter makes of a text about to be sent now, by entry
/// label: the entries that refuse the send, and those that would hold the
/// message for review.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedOutgoingTextCheck {
    pub blocked: Vec<String>,
    pub held: Vec<String>,
    /// AutoMod reasons that refuse the text, beside the word-filter entries.
    pub blocked_reasons: Vec<super::automod::ScopedAutoModReason>,
    /// AutoMod reasons that would hold the text.
    pub held_reasons: Vec<super::automod::ScopedAutoModReason>,
}

/// A compiled matcher's or a revision outcome's key: what the records it
/// was built from hash to.
type FilterKey = [u8; 32];

/// What the filter found in one revision's text under one masking and one
/// holding matcher: the original bytes to mask, and the labels of the
/// entries that hold it.
#[derive(Debug, Default)]
struct RevisionOutcome {
    mask: Vec<(usize, usize)>,
    holds: Vec<String>,
}

/// This app's compiled matchers and revision outcomes (see the module doc),
/// in memory only. Held by `registry::ScopedRoomRuntime`.
#[derive(Default)]
pub(crate) struct ScopedWordFilters {
    cache: Mutex<FilterCache>,
    /// Test-only: the time the filter reads instead of the system clock.
    #[cfg(test)]
    clock: Mutex<Option<u64>>,
}

#[derive(Default)]
struct FilterCache {
    matchers: BTreeMap<FilterKey, Arc<Matcher>>,
    outcomes: BTreeMap<(RoomOperationId, FilterKey, FilterKey), Arc<RevisionOutcome>>,
}

impl ScopedWordFilters {
    fn cache(&self) -> std::sync::MutexGuard<'_, FilterCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The matcher `key` names, built by `build` outside the lock when none
    /// is kept.
    fn matcher(&self, key: FilterKey, build: impl FnOnce() -> Matcher) -> Arc<Matcher> {
        if let Some(matcher) = self.cache().matchers.get(&key) {
            return Arc::clone(matcher);
        }
        let built = Arc::new(build());
        let mut cache = self.cache();
        if cache.matchers.len() >= MAX_CACHED_MATCHERS {
            cache.matchers.clear();
        }
        cache.matchers.insert(key, Arc::clone(&built));
        built
    }

    fn outcome(
        &self,
        key: &(RoomOperationId, FilterKey, FilterKey),
    ) -> Option<Arc<RevisionOutcome>> {
        self.cache().outcomes.get(key).cloned()
    }

    fn remember(
        &self,
        key: (RoomOperationId, FilterKey, FilterKey),
        outcome: Arc<RevisionOutcome>,
    ) {
        let mut cache = self.cache();
        if cache.outcomes.len() >= MAX_CACHED_OUTCOMES {
            cache.outcomes.clear();
        }
        cache.outcomes.insert(key, outcome);
    }

    /// Now, as the filter reads it: when a held message is gone.
    pub(super) fn now_ms(&self) -> Result<u64, ScopedRoomError> {
        #[cfg(test)]
        if let Some(now_ms) = *self.clock.lock().unwrap_or_else(PoisonError::into_inner) {
            return Ok(now_ms);
        }
        hub_core::time::unix_now_ms().map_err(|_| ScopedRoomError::ClockUnavailable)
    }

    /// Test-only: the filter reads `now_ms` as the time from now on.
    #[cfg(test)]
    pub(super) fn set_clock(&self, now_ms: u64) {
        *self.clock.lock().unwrap_or_else(PoisonError::into_inner) = Some(now_ms);
    }
}

/// Which entries a matcher compiles: the masking ones, or the ones that
/// hold a message (hold and block).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Mask,
    Hold,
}

impl Purpose {
    const fn tag(self) -> u8 {
        match self {
            Self::Mask => 1,
            Self::Hold => 2,
        }
    }

    fn wants(self, action: RoomWordFilterAction) -> bool {
        (action == RoomWordFilterAction::MASK) == (self == Self::Mask)
    }
}

/// One version of the whole filter: the settings record and the page
/// records it is made of.
struct FilterRule<'a> {
    settings: Option<&'a GovernanceWordFilterVersion>,
    pages: Vec<&'a GovernanceWordFilterVersion>,
}

impl<'a> FilterRule<'a> {
    /// The current filter: each part's current record.
    fn current(state: &'a GovernanceState) -> Self {
        Self {
            settings: state.word_filter_settings(),
            pages: state.word_filter_pages().collect(),
        }
    }

    fn settings(&self) -> Option<&'a RoomWordFilterSetAction> {
        match &self.settings?.part {
            GovernanceWordFilterPart::Settings(settings) => Some(settings),
            GovernanceWordFilterPart::Page { .. } => None,
        }
    }

    fn hold_days(&self) -> u8 {
        self.settings()
            .map_or(SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS, |settings| {
                settings.hold_days
            })
    }

    fn presets(&self) -> &'a [RoomWordFilterPreset] {
        match self.settings() {
            Some(settings) => settings.presets.as_slice(),
            None => &[],
        }
    }

    fn entries(&self) -> impl Iterator<Item = &'a RoomWordFilterEntry> + '_ {
        self.pages
            .iter()
            .copied()
            .flat_map(|version| match &version.part {
                GovernanceWordFilterPart::Page { entries, .. } => entries.as_slice(),
                GovernanceWordFilterPart::Settings(_) => &[],
            })
    }

    /// What a matcher of `purpose` built from this version is kept under.
    fn key(&self, purpose: Purpose) -> FilterKey {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[purpose.tag()]);
        for version in self.settings.iter().chain(&self.pages) {
            hasher.update(version.operation_id.as_bytes());
        }
        *hasher.finalize().as_bytes()
    }

    /// Every entry and built-in word a matcher of `purpose` compiles.
    fn terms(&self, purpose: Purpose) -> Vec<FilterTerm<'a>> {
        let mut terms: Vec<FilterTerm<'a>> = self
            .entries()
            .filter(|entry| purpose.wants(entry.action))
            .map(|entry| FilterTerm {
                text: entry.text.as_str(),
                prefix: entry.match_mode == RoomWordFilterMatch::PREFIX,
                action: entry.action,
                label: entry_label(entry),
            })
            .collect();
        for preset in self.presets() {
            if !purpose.wants(preset.action) {
                continue;
            }
            terms.extend(presets::words(preset.list).iter().map(|word| FilterTerm {
                text: word.as_str(),
                prefix: false,
                action: preset.action,
                label: word.clone(),
            }));
        }
        terms
    }
}

/// How a match of `entry` is named: its text, a prefix one with a `*`.
fn entry_label(entry: &RoomWordFilterEntry) -> String {
    if entry.match_mode == RoomWordFilterMatch::PREFIX {
        format!("{}*", entry.text.as_str())
    } else {
        entry.text.as_str().to_owned()
    }
}

/// Every label of `matches`, each once, in the order first matched.
fn labels<'a>(matches: impl Iterator<Item = &'a matcher::FilterMatch>) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for found in matches {
        if !labels.contains(&found.label) {
            labels.push(found.label.clone());
        }
    }
    labels
}

/// Whether `account_id` holds `moderate_messages` in `state`.
fn may_moderate(state: &GovernanceState, account_id: AccountId) -> bool {
    state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(RoomPermissions::MODERATE_MESSAGES))
}

/// A message's content as the local account shows it
/// ([`ScopedRoomUseCases::filter_message_content`]).
pub(super) struct ShownContent {
    pub(super) content: ScopedMessageContent,
    pub(super) references: Vec<ScopedTextReference>,
    pub(super) review: Option<ScopedMessageReview>,
}

/// What the word filter made of one message revision's text: the text as it
/// shows, its references' ranges in that text (`super::text_refs`), and why
/// it waits for review, if it does.
pub(super) struct FilteredRevision {
    pub(super) text: Option<String>,
    pub(super) references: Vec<ScopedTextReference>,
    pub(super) review: Option<ScopedMessageReview>,
}

/// Who reads a Space's messages and when: the local account, whether it
/// reviews held ones, and now, when a held message is gone.
#[derive(Clone, Copy, Debug)]
pub(super) struct HeldReader {
    account_id: AccountId,
    reviews: bool,
    now_ms: u64,
}

impl HeldReader {
    /// Whether this reader is shown a message by `author_account_id` that
    /// `review` says waits: always one that does not, else to its author and
    /// to a reviewer, until it is gone.
    pub(super) fn shows_review(
        &self,
        author_account_id: AccountId,
        review: Option<&ScopedMessageReview>,
    ) -> bool {
        review.is_none_or(|review| {
            self.now_ms < review.expires_at_ms
                && (self.reviews || author_account_id == self.account_id)
        })
    }

    /// [`Self::shows_review`] for a message view.
    pub(super) fn shows(&self, view: &ScopedMessageView) -> bool {
        self.shows_review(view.author_account_id, view.review.as_ref())
    }
}

impl ScopedRoomUseCases {
    /// `room_id`'s word filter (see the module doc). Requires the local
    /// account to be a current member ([`ScopedRoomError::NotSpaceMember`]).
    pub fn word_filter(&self, room_id: RoomId) -> Result<ScopedWordFilter, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let rule = FilterRule::current(&state);
        Ok(ScopedWordFilter {
            entries: rule.entries().cloned().collect(),
            presets: rule.presets().to_vec(),
            hold_days: rule.hold_days(),
            can_moderate: may_moderate(&state, local_account_id),
        })
    }

    /// Makes `rule` the Space's word filter (see the module doc): one signed
    /// `WORD_FILTER_SET` when the settings change, and one
    /// `WORD_FILTER_ENTRIES_SET` for each page of 100 entries whose entries
    /// change, a page left empty included, in one batch. Returns their
    /// operation ids, none when nothing changes. Refused before anything is
    /// signed, as a typed [`ScopedRoomError`]: more than 1,000 entries
    /// ([`ScopedRoomError::WordFilterEntriesExceeded`]), a malformed entry, a
    /// list named twice or hold days outside 1 to 90
    /// ([`ScopedRoomError::ControlShape`]), a device whose account is no
    /// member, a deleted Space, and an account without `moderate_messages`
    /// ([`ScopedRoomError::Rejected`] with `WordFilterPermissionDenied`).
    pub fn set_word_filter(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        rule: &ScopedWordFilterRule,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let max = ROOM_WORD_FILTER_PAGES * ROOM_WORD_FILTER_PAGE_ENTRIES;
        if rule.entries.len() > max {
            return Err(ScopedRoomError::WordFilterEntriesExceeded {
                max,
                actual: rule.entries.len(),
            });
        }
        for entry in &rule.entries {
            entry.validate_shape()?;
        }
        if !(1..=hub_core::limits::ROOM_WORD_FILTER_MAX_HOLD_DAYS).contains(&rule.hold_days) {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: usize::from(rule.hold_days),
                    limit: usize::from(hub_core::limits::ROOM_WORD_FILTER_MAX_HOLD_DAYS),
                },
            ));
        }
        let mut presets = rule.presets.clone();
        presets.sort_by_key(|preset| preset.list.code());
        let settings = RoomWordFilterSetAction {
            version: WireVersion::new(),
            presets: BoundedVec::new(presets)?,
            hold_days: rule.hold_days,
            ext: Default::default(),
        };
        settings.validate_shape()?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_space(&state)?;
        if !may_moderate(&state, account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::WordFilterPermissionDenied,
            ));
        }

        let current = FilterRule::current(&state);
        let unchanged_settings = match current.settings() {
            Some(held) => *held == settings,
            None => {
                settings.presets.is_empty()
                    && settings.hold_days == SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS
            }
        };
        let mut controls = Vec::new();
        if !unchanged_settings {
            controls.push(RoomScopedControlAction::word_filter_set(&settings)?);
        }
        let held_pages: BTreeMap<u8, &[RoomWordFilterEntry]> = current
            .pages
            .iter()
            .filter_map(|version| match &version.part {
                GovernanceWordFilterPart::Page { page, entries } => {
                    Some((*page, entries.as_slice()))
                }
                GovernanceWordFilterPart::Settings(_) => None,
            })
            .collect();
        let mut wanted_pages = rule.entries.chunks(ROOM_WORD_FILTER_PAGE_ENTRIES);
        for page in 0..ROOM_WORD_FILTER_PAGES {
            let page = u8::try_from(page).unwrap_or(u8::MAX);
            let wanted = wanted_pages.next().unwrap_or(&[]);
            let held = held_pages.get(&page).copied().unwrap_or(&[]);
            if wanted == held {
                continue;
            }
            let action = RoomWordFilterEntriesSetAction {
                version: WireVersion::new(),
                page,
                entries: BoundedVec::new(wanted.to_vec())?,
                ext: Default::default(),
            };
            controls.push(RoomScopedControlAction::word_filter_entries_set(&action)?);
        }
        if controls.is_empty() {
            return Ok(Vec::new());
        }

        let mut signed = Vec::with_capacity(controls.len());
        for control in &controls {
            let record = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                control,
                &signed,
                now_ms,
            )?;
            signed.push(record);
        }
        let operation_ids = signed
            .iter()
            .map(|record| record.unsigned.operation_id)
            .collect();

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // The filter masks and holds what every channel shows.
        let mut scopes = vec![StateInvalidationScope::Space { room_id }];
        scopes.extend(
            projection::known_channel_ids(&self.app, room_id)?
                .into_iter()
                .map(|channel_id| StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }),
        );
        self.commit_operations(room_id, signed, Vec::new(), &authorities, scopes)?;
        Ok(operation_ids)
    }

    /// Approves the revision `revision_operation_id` of the message
    /// `create_operation_id` creates in `channel_id`, which the word filter
    /// holds (`MESSAGE_APPROVED`, see the module doc): it shows to everyone
    /// on every device once the approval reaches it. Refused before anything
    /// is signed, as a typed [`ScopedRoomError`]: a device whose account is
    /// no member or does not read the channel, a deleted channel or Space, an
    /// account without `moderate_messages` ([`ScopedRoomError::Rejected`]
    /// with `MessageApprovalPermissionDenied`), and a revision that is not
    /// the message's current one or waits for review no more -- edited,
    /// deleted, approved or gone meanwhile, or never held
    /// ([`ScopedRoomError::HeldMessageNotFound`]). Returns the approval's
    /// own operation id.
    pub fn approve_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        revision_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_channel(&state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        if !may_moderate(&state, account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::MessageApprovalPermissionDenied,
            ));
        }
        let not_held = || ScopedRoomError::HeldMessageNotFound {
            room_id,
            channel_id,
            revision_operation_id,
        };
        self.settle_permissions_held(room_id, index::PermissionTarget::Channel(channel_id))?;
        index::ensure_index_ready_held(&self.app, room_id)?;
        let message = self
            .resolve_message(room_id, channel_id, create_operation_id)?
            .ok_or_else(not_held)?;
        let current = match &message.current {
            Some(current)
                if !message.deleted && current.unsigned.operation_id == revision_operation_id =>
            {
                current
            }
            _ => return Err(not_held()),
        };
        let text = match self.open_message_body(device, room_id, channel_id, current)? {
            MessageBodyRead::Opened(body) => body.payload.text.map(|text| text.into_inner()),
            MessageBodyRead::ContentPending
            | MessageBodyRead::KeyPending
            | MessageBodyRead::Malformed
            | MessageBodyRead::NeedsNewerVersion => return Err(not_held()),
        };
        let now = self.app.scoped_room_runtime.word_filters().now_ms()?;
        let filtered = self.filter_revision(&state, channel_id, current, text, &[])?;
        if filtered
            .review
            .is_none_or(|review| now >= review.expires_at_ms)
        {
            return Err(not_held());
        }

        let action = RoomMessageApprovedAction {
            version: WireVersion::new(),
            revision_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::message_approved(&action)?;
        let approval = governance::sign(
            &self.app,
            device,
            authoring::channel_scope(room_id, channel_id),
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let approval_operation_id = approval.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // The message shows in its channel, and leaves the Space's queue.
        self.commit_one(
            room_id,
            approval,
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        )?;
        Ok(approval_operation_id)
    }

    /// Every message of `room_id` that waits for review, newest first, at
    /// most [`MAX_SCOPED_HELD_MESSAGES`]: of every text channel the local
    /// account reads, the messages created inside the hold window -- the
    /// current hold days back from now -- whose current revision the filter
    /// holds, at most `MAX_HELD_SCAN_PER_CHANNEL` inspected per channel.
    /// Each view is the one a page shows, its `review` set. A revision
    /// already judged is not decrypted again. Requires `moderate_messages`
    /// ([`ScopedRoomError::Rejected`] with `MessageApprovalPermissionDenied`)
    /// and membership ([`ScopedRoomError::NotSpaceMember`]).
    pub fn held_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<Vec<ScopedHeldMessage>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        if !may_moderate(&state, local_account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::MessageApprovalPermissionDenied,
            )
            .into());
        }
        if (state.word_filter_versions().is_empty() && state.automod_versions().is_empty())
            || state.is_archived()
        {
            return Ok(Vec::new());
        }
        index::ensure_index_ready(&self.app, room_id)?;
        let reader = self.held_reader(&state)?;
        let window_ms = u64::from(FilterRule::current(&state).hold_days()) * DAY_MS;
        let oldest_ms = reader
            .now_ms
            .saturating_sub(window_ms)
            .saturating_sub(ALLOWED_CLOCK_SKEW_MS);
        let mut held = Vec::new();
        for (channel_id, channel) in state.channels() {
            if !carries_messages(channel.channel_type) || channel.archived.is_some() {
                continue;
            }
            let Some(history) = state.channel_history(local_account_id, channel_id) else {
                continue;
            };
            let mut views = self.held_in_channel(
                device, room_id, channel_id, &state, history, oldest_ms, &reader,
            )?;
            self.mark_message_views(device, room_id, channel_id, &state, &mut views)?;
            held.extend(views.into_iter().map(|message| ScopedHeldMessage {
                channel_id,
                message,
            }));
        }
        // Newest held revision first: its review ends last.
        held.sort_by_key(|item| {
            Reverse((
                item.message
                    .review
                    .as_ref()
                    .map(|review| review.expires_at_ms),
                item.message.created_at_ms,
                item.message.create_operation_id,
            ))
        });
        held.truncate(MAX_SCOPED_HELD_MESSAGES);
        Ok(held)
    }

    /// What the Space's word filter makes of `text` if the local account
    /// sent it now (see the module doc): the entries that refuse it and
    /// those that would hold it, which a composer shows before sending.
    /// Requires membership ([`ScopedRoomError::NotSpaceMember`]).
    /// `refs` are the text's references as byte ranges, as a send hands them: the people and
    /// roles they name count toward AutoMod's mention limit (external findings 5, B10).
    pub fn check_outgoing_text(
        &self,
        room_id: RoomId,
        text: &str,
        refs: &[TextRef],
    ) -> Result<ScopedOutgoingTextCheck, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        Ok(self.outgoing_check(&state, self.local_account_id()?, text, refs))
    }

    /// The honest sender's refusal (see the module doc): `text`, about to be
    /// signed in `state`'s Space, is refused with
    /// [`ScopedRoomError::WordFilterBlocked`] when a block entry or an
    /// AutoMod block rule matches it.
    pub(super) fn refuse_blocked_text(
        &self,
        state: &GovernanceState,
        text: &str,
        refs: &[TextRef],
    ) -> Result<(), ScopedRoomError> {
        let check = self.outgoing_check(state, self.local_account_id()?, text, refs);
        if check.blocked.is_empty() && check.blocked_reasons.is_empty() {
            return Ok(());
        }
        let mut entries = check.blocked;
        entries.extend(
            check
                .blocked_reasons
                .iter()
                .map(|reason| reason.name().to_owned()),
        );
        Err(ScopedRoomError::WordFilterBlocked {
            room_id: state.room_id(),
            entries,
        })
    }

    /// Composer and send use the current rule, which honest authoring anchors.
    fn outgoing_check(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        text: &str,
        refs: &[TextRef],
    ) -> ScopedOutgoingTextCheck {
        if (state.word_filter_versions().is_empty() && state.automod_versions().is_empty())
            || text.is_empty()
        {
            return ScopedOutgoingTextCheck::default();
        }
        let mut check = ScopedOutgoingTextCheck::default();
        if !state.word_filter_versions().is_empty() {
            let rule = FilterRule::current(state);
            let filters = self.app.scoped_room_runtime.word_filters();
            let matcher = filters.matcher(rule.key(Purpose::Hold), || {
                Matcher::build(rule.terms(Purpose::Hold))
            });
            let found = matcher.find(&Normalized::of(text));
            let blocked =
                |found: &&matcher::FilterMatch| found.action == RoomWordFilterAction::BLOCK;
            check.blocked = labels(found.iter().filter(blocked));
            check.held = labels(found.iter().filter(|found| !blocked(found)));
        }
        for (reason, action) in self.automod_outgoing(state, account_id, text, refs) {
            if action == hub_core::room_scoped_control::RoomAutoModAction::BLOCK {
                check.blocked_reasons.push(reason);
            } else {
                check.held_reasons.push(reason);
            }
        }
        check
    }

    /// Who reads `state`'s Space here, and when (see [`HeldReader`]).
    pub(super) fn held_reader(
        &self,
        state: &GovernanceState,
    ) -> Result<HeldReader, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        Ok(HeldReader {
            account_id,
            reviews: may_moderate(state, account_id),
            now_ms: self.app.scoped_room_runtime.word_filters().now_ms()?,
        })
    }

    /// `content`, the content of `revision` of a message in `channel_id`
    /// of `room_id` whose payload region is `ext`, as the local account
    /// shows it: its references resolved and its text masked
    /// (`super::text_refs`), with the references' ranges in that text, and
    /// why it waits for review, if it does (see the module doc). Content
    /// without text to read passes through.
    pub(super) fn filter_message_content(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        revision: &SignedRoomScopedOperation,
        content: ScopedMessageContent,
        ext: &ChannelMessagePayloadExt,
    ) -> Result<ShownContent, ScopedRoomError> {
        self.filter_message_content_in_state(room_id, channel_id, revision, content, ext, None)
    }

    pub(super) fn filter_message_content_in_state(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        revision: &SignedRoomScopedOperation,
        content: ScopedMessageContent,
        ext: &ChannelMessagePayloadExt,
        state: Option<&Arc<GovernanceState>>,
    ) -> Result<ShownContent, ScopedRoomError> {
        match content {
            ScopedMessageContent::Available {
                text,
                attachments,
                gif,
                gif_invalid,
                sticker,
            } => {
                let state = match state {
                    Some(state) => Arc::clone(state),
                    None => governance::state(&self.app, room_id)?,
                };
                // External findings 5, B14: a file's name is masked as the text is.
                let attachments = attachments
                    .into_iter()
                    .map(|mut attachment| {
                        attachment.file_name = self.masked(&state, &attachment.file_name);
                        attachment
                    })
                    .collect();
                // A GIF's text is the protocol fallback `GIF`, never the
                // author's words; its title is (review M9): the filter masks
                // or holds the title as it would the text.
                if let Some(mut gif) = gif {
                    let title = gif.gif.title.as_str().to_owned();
                    let filtered =
                        self.filter_revision(&state, channel_id, revision, Some(title), &[])?;
                    if let Some(masked) = filtered.text {
                        gif.gif.title = hub_core::giphy::GiphyTitle::sanitized(&masked);
                    }
                    return Ok(ShownContent {
                        content: ScopedMessageContent::Available {
                            text: None,
                            attachments,
                            gif: Some(gif),
                            gif_invalid,
                            sticker,
                        },
                        references: Vec::new(),
                        review: filtered.review,
                    });
                }
                if gif_invalid {
                    return Ok(ShownContent {
                        content: ScopedMessageContent::Available {
                            text: None,
                            attachments,
                            gif,
                            gif_invalid,
                            sticker,
                        },
                        references: Vec::new(),
                        review: None,
                    });
                }
                let refs = self.local_shown_refs(&state, room_id, text.as_deref(), ext)?;
                let filtered = self.filter_revision(&state, channel_id, revision, text, &refs)?;
                Ok(ShownContent {
                    content: ScopedMessageContent::Available {
                        text: filtered.text,
                        attachments,
                        gif,
                        gif_invalid,
                        sticker,
                    },
                    references: filtered.references,
                    review: filtered.review,
                })
            }
            content => Ok(ShownContent {
                content,
                references: Vec::new(),
                review: None,
            }),
        }
    }

    /// What the local account shows for the references of `ext` in the
    /// wire `text` of a message of `room_id` (`super::text_refs`).
    pub(super) fn local_shown_refs(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        text: Option<&str>,
        ext: &ChannelMessagePayloadExt,
    ) -> Result<Vec<ShownRef>, ScopedRoomError> {
        let Some(text) = text else {
            return Ok(Vec::new());
        };
        if valid_text_refs(text, ext).is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.shown_refs(state, room_id, self.local_account_id()?, text, ext))
    }

    /// What the word filter makes of `text`, the wire text of `revision` of
    /// a message in `channel_id` (see the module doc): masked by the current
    /// rule outside the references `refs` show for it, which it then shows
    /// (`super::text_refs::compose`), and held by the rule at its signed
    /// causal position unless an approval in `state` names it. The masked
    /// ranges and the hold are judged once per revision and rule, on the
    /// wire text.
    pub(super) fn filter_revision(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        revision: &SignedRoomScopedOperation,
        text: Option<String>,
        refs: &[ShownRef],
    ) -> Result<FilteredRevision, ScopedRoomError> {
        let Some(text) = text else {
            return Ok(FilteredRevision {
                text: None,
                references: Vec::new(),
                review: None,
            });
        };
        let revision_operation_id = revision.unsigned.operation_id;
        let created_at_ms = revision.unsigned.id_body.created_at_ms;
        let filters = self.app.scoped_room_runtime.word_filters();
        let reasons =
            super::automod::revision_reasons(&self.app, state, channel_id, revision, &text, refs)?;
        let approved = state.is_approved(channel_id, revision_operation_id);
        if state.word_filter_versions().is_empty() {
            let (text, references) = compose(&text, &[], refs);
            let review = (!reasons.is_empty() && !approved).then(|| ScopedMessageReview {
                revision_operation_id,
                entries: Vec::new(),
                reasons,
                expires_at_ms: created_at_ms.saturating_add(
                    u64::from(SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS).saturating_mul(DAY_MS),
                ),
            });
            return Ok(FilteredRevision {
                text: Some(text),
                references,
                review,
            });
        }
        let current = FilterRule::current(state);
        let at = FilterRule::at_revision(&self.app, state, revision)?;
        let key = (
            revision_operation_id,
            current.key(Purpose::Mask),
            at.key(Purpose::Hold),
        );
        let outcome = filters.outcome(&key).unwrap_or_else(|| {
            let masking = filters.matcher(key.1, || Matcher::build(current.terms(Purpose::Mask)));
            let holding = filters.matcher(key.2, || Matcher::build(at.terms(Purpose::Hold)));
            let normalized = Normalized::of(&text);
            let outcome = Arc::new(RevisionOutcome {
                mask: masking
                    .find(&normalized)
                    .iter()
                    .map(|found| (found.start, found.end))
                    .collect(),
                holds: labels(holding.find(&normalized).iter()),
            });
            filters.remember(key, Arc::clone(&outcome));
            outcome
        });
        let (text, references) = compose(&text, &outcome.mask, refs);
        let review = ((!outcome.holds.is_empty() || !reasons.is_empty()) && !approved).then(|| {
            ScopedMessageReview {
                revision_operation_id,
                entries: outcome.holds.clone(),
                reasons,
                expires_at_ms: created_at_ms
                    .saturating_add(u64::from(current.hold_days()).saturating_mul(DAY_MS)),
            }
        });
        Ok(FilteredRevision {
            text: Some(text),
            references,
            review,
        })
    }

    /// External findings 5, B14: `text`, Space text that is no message body -- a thread's
    /// title, an attachment's file name -- masked by the current rule. Such text cannot wait
    /// for review, so what would hold a message is masked in it too.
    pub(in crate::scoped_room) fn masked(&self, state: &GovernanceState, text: &str) -> String {
        masked_text(&self.app, state, text)
    }

    /// External findings 5, B9: the poll card `poll` of the message `target` in `channel_id`
    /// as the word filter and AutoMod show it -- its question and options masked by the current
    /// rule as message text is -- and why the message waits for review for them: a holding
    /// entry in them by the rule at the message's current revision, or AutoMod's link or
    /// mention rule, unless an approval names the revision. `None` when nothing holds it.
    pub(in crate::scoped_room) fn filter_poll(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: RoomOperationId,
        poll: &mut super::ScopedPollView,
    ) -> Result<Option<ScopedMessageReview>, ScopedRoomError> {
        let Some(resolved) = self.resolve_message(room_id, channel_id, target)? else {
            return Ok(None);
        };
        let Some(revision) = resolved.current.as_ref() else {
            return Ok(None);
        };
        let filters = self.app.scoped_room_runtime.word_filters();
        let mut holds = Vec::new();
        if !state.word_filter_versions().is_empty() {
            let current = FilterRule::current(state);
            let at = FilterRule::at_revision(&self.app, state, revision)?;
            let masking = filters.matcher(current.key(Purpose::Mask), || {
                Matcher::build(current.terms(Purpose::Mask))
            });
            let holding = filters.matcher(at.key(Purpose::Hold), || {
                Matcher::build(at.terms(Purpose::Hold))
            });
            let texts = std::iter::once(&mut poll.question)
                .chain(poll.options.iter_mut().map(|option| &mut option.text));
            for text in texts {
                let normalized = Normalized::of(text);
                let mask: Vec<(usize, usize)> = masking
                    .find(&normalized)
                    .iter()
                    .map(|found| (found.start, found.end))
                    .collect();
                for label in labels(holding.find(&normalized).iter()) {
                    if !holds.contains(&label) {
                        holds.push(label);
                    }
                }
                if !mask.is_empty() {
                    *text = compose(text, &mask, &[]).0;
                }
            }
        }
        let revision_operation_id = revision.unsigned.operation_id;
        if state.is_approved(channel_id, revision_operation_id) {
            return Ok(None);
        }
        let mut written = poll.question.clone();
        for option in &poll.options {
            written.push('\n');
            written.push_str(&option.text);
        }
        let reasons = super::automod::revision_text_reasons(&self.app, state, revision, &written)?;
        if holds.is_empty() && reasons.is_empty() {
            return Ok(None);
        }
        Ok(Some(ScopedMessageReview {
            revision_operation_id,
            entries: holds,
            reasons,
            expires_at_ms: revision.unsigned.id_body.created_at_ms.saturating_add(
                u64::from(FilterRule::current(state).hold_days()).saturating_mul(DAY_MS),
            ),
        }))
    }

    /// Whether `revision` of a message in `channel_id` is known not to wait
    /// for review without reading it: approved, or judged already and
    /// matching no holding entry.
    fn cleared_revision(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        revision: &SignedRoomScopedOperation,
    ) -> Result<bool, ScopedRoomError> {
        let revision_operation_id = revision.unsigned.operation_id;
        if state.is_approved(channel_id, revision_operation_id) {
            return Ok(true);
        }
        // AutoMod's link, mention and spam reasons depend on the text and the
        // author's previous messages, so a revision it may hold is never
        // skipped unread.
        if !state.automod_versions().is_empty() {
            return Ok(false);
        }
        let at = FilterRule::at_revision(&self.app, state, revision)?;
        let key = (
            revision_operation_id,
            FilterRule::current(state).key(Purpose::Mask),
            at.key(Purpose::Hold),
        );
        Ok(self
            .app
            .scoped_room_runtime
            .word_filters()
            .outcome(&key)
            .is_some_and(|outcome| outcome.holds.is_empty()))
    }

    /// The messages of `channel_id` whose current revision may wait for
    /// review -- created, or edited (R5-D-01), at or after `oldest_ms` -- that
    /// wait for review and `reader` is shown, newest first (see
    /// [`Self::held_messages`]). A held edit waits from its own signed time,
    /// so an edit inside the window of a create older than it is found by the
    /// channel's edit times, never by scanning older creates.
    #[allow(clippy::too_many_arguments)]
    fn held_in_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        history: ScopedChannelHistory,
        oldest_ms: u64,
        reader: &HeldReader,
    ) -> Result<Vec<ScopedMessageView>, ScopedProjectionError> {
        let mut candidates: BTreeMap<RoomOperationId, (u64, bool)> = BTreeMap::new();
        let mut before = None;
        let mut inspected = 0_usize;
        'creates: loop {
            let (window, next) =
                self.timeline_scan(room_id, channel_id, history, before, HELD_SCAN_PAGE)?;
            for (created_at_ms, create_operation_id) in window.iter().rev() {
                if *created_at_ms < oldest_ms || inspected >= MAX_HELD_SCAN_PER_CHANNEL {
                    break 'creates;
                }
                inspected += 1;
                candidates.insert(*create_operation_id, (*created_at_ms, false));
            }
            match next {
                Some(position) => before = Some(position),
                None => break,
            }
        }
        for create_operation_id in index::edited_since(
            self.app.store(),
            room_id,
            channel_id,
            oldest_ms,
            MAX_HELD_SCAN_PER_CHANNEL,
        )? {
            candidates
                .entry(create_operation_id)
                .or_insert((oldest_ms, true));
        }
        let mut candidates: Vec<_> = candidates.into_iter().collect();
        candidates.sort_by_key(|(_, (created_at_ms, _))| *created_at_ms);
        let mut held = Vec::new();
        for (create_operation_id, (created_at_ms, edited)) in candidates {
            let Some(view) = self.held_view(
                device,
                room_id,
                channel_id,
                state,
                edited.then_some(history),
                create_operation_id,
                reader,
            )?
            else {
                continue;
            };
            let _ = created_at_ms;
            held.push(view);
        }
        Ok(held)
    }

    /// The view of the create `create_operation_id` when its current
    /// revision waits for review and `reader` is shown it; `history`, when
    /// given, must show the create too.
    #[allow(clippy::too_many_arguments)]
    fn held_view(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        history: Option<ScopedChannelHistory>,
        create_operation_id: RoomOperationId,
        reader: &HeldReader,
    ) -> Result<Option<ScopedMessageView>, ScopedProjectionError> {
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        if history
            .is_some_and(|history| !history.shows(message.create.unsigned.id_body.created_at_ms))
        {
            return Ok(None);
        }
        let Some(current) = &message.current else {
            return Ok(None);
        };
        if message.deleted || self.cleared_revision(state, channel_id, current)? {
            return Ok(None);
        }
        let view = self.open_scoped_message_view(device, room_id, channel_id, &message, None)?;
        Ok((view.review.is_some() && reader.shows(&view)).then_some(view))
    }
}

/// [`ScopedRoomUseCases::masked`] for a caller that holds the app alone.
pub(in crate::scoped_room) fn masked_text(
    app: &crate::HubApp,
    state: &GovernanceState,
    text: &str,
) -> String {
    if state.word_filter_versions().is_empty() {
        return text.to_owned();
    }
    let current = FilterRule::current(state);
    let filters = app.scoped_room_runtime.word_filters();
    let normalized = Normalized::of(text);
    let mut mask = Vec::new();
    for purpose in [Purpose::Mask, Purpose::Hold] {
        let matcher = filters.matcher(current.key(purpose), || {
            Matcher::build(current.terms(purpose))
        });
        mask.extend(
            matcher
                .find(&normalized)
                .iter()
                .map(|found| (found.start, found.end)),
        );
    }
    mask.sort_unstable();
    if mask.is_empty() {
        return text.to_owned();
    }
    compose(text, &mask, &[]).0
}
