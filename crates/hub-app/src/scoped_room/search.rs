//! Local message search over the scoped projection (ADR 0055 plan slice
//! S22): [`ScopedRoomUseCases::search_messages`] is a per-channel, bounded,
//! newest-first scan of the channel's own listed creates the local
//! account's history there shows (ADR 0055 plan slice S35), from the
//! content index (ADR 0055 plan slice S46e, design section 7,
//! [`super::index::ScopedRoomUseCases::timeline_scan`]) rather than a
//! content fold, each opened on demand through the exact same
//! [`super::projection::ScopedRoomUseCases::open_scoped_message_view`]
//! [`super::projection::ScopedRoomUseCases::messages`] itself uses -- so an
//! edit's *current* text is what matches, a deleted message never matches,
//! a message without effect is never even a candidate (it is never in the
//! index's timeline at all) and one held back by its chain's current
//! profile never matches (ADR 0055 plan slice S31b). There is no persisted
//! plaintext index of any kind: every call decrypts only the candidates it
//! actually inspects, never the whole channel up front, and nothing here
//! ever writes anything.
//!
//! Mirrors [`crate::rooms::search`] (the legacy per-channel search) in
//! shape -- bounded newest-first scan, typed query validation, a query
//! digest bound into the resume cursor, per-call work bounds -- adapted to
//! the scoped model in three ways: G9's `(created_at_ms, operation_id)`
//! order stands in for legacy's `(logical_order, message_id)`; the access
//! gate is [`super::ScopedRoomError::NoChannelAccess`] (a current channel
//! access grant), the same check [`super::projection::ScopedRoomUseCases::messages`]
//! already makes, rather than a room-membership plus retained-segment
//! check; and there is no room-revision staleness concept at all -- a
//! scoped channel's G9 positions never renumber underneath a resume cursor
//! the way a legacy room's `logical_order` can, so this cursor carries no
//! revision and can never go stale, only run out of older messages.
//!
//! # Matching and normalization
//!
//! A candidate matches when the normalized query is a substring of its
//! normalized text, or of the normalized `file_name` of any of its
//! attachment references -- nothing else (not media type, not an
//! attachment's own display order). [`normalize_search_text`] is the one
//! function used for both the query and every candidate's own haystack:
//! Unicode NFKD, drop every combining mark
//! (`unicode_normalization::char::is_combining_mark`), lowercase, then
//! collapse whitespace to single ASCII spaces. NFKD decomposition plus
//! stripping combining marks is what makes this accent-insensitive (a
//! query of "istanbul" finds "İstanbul", "cafe" finds "Café") on top of the
//! plain case-folding every other search-ish index in this crate already
//! does ([`hub_store::profile_cache`]'s own `normalize`, which composes
//! instead of decomposing, since it has no accent-insensitivity
//! requirement of its own).
//!
//! # Work bounds and the resume cursor
//!
//! A single call never inspects more than
//! [`MAX_SCOPED_MESSAGE_SEARCH_INSPECTED_CANDIDATES`] candidates or
//! accumulates more than [`MAX_SCOPED_MESSAGE_SEARCH_NORMALIZED_BYTES`] of
//! normalized haystack -- the same two ceilings
//! [`crate::rooms::search`] already uses, reused here rather than
//! re-derived. [`ScopedMessageSearchCursor`] carries the exact G9 position
//! (as a [`super::ScopedMessageCursor`]) of the last candidate a call
//! actually inspected, plus a digest of the query that produced it, so a
//! resumed call can never silently answer a *different* question than the
//! one its cursor was issued for ([`ScopedMessageSearchError::CursorQueryMismatch`])
//! or drift onto another room/channel's paging
//! ([`ScopedMessageSearchError::CursorScopeMismatch`]). [`scan_search_candidates`]
//! is the shared scan loop both [`ScopedRoomUseCases::search_messages`]
//! (the real bounds) and [`super::search_tests`] (tiny bounds, over a
//! handful of real messages) drive, so the two work bounds' own stopping
//! behaviour is provable without authoring thousands of messages.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

use super::{
    ScopedMessageContent, ScopedMessageCursor, ScopedMessageView, ScopedProjectionError,
    ScopedRoomError, ScopedRoomUseCases, channel_settings, delivery::ScopedDeliveryWatermarks,
    governance, index,
};

/// Bounds one [`ScopedRoomUseCases::search_messages`] page's own result
/// count. `limit` is clamped into `1..=` this, never rejected -- the same
/// convention [`super::projection::MAX_SCOPED_MESSAGE_PAGE_MESSAGES`]'s own
/// clamp at [`super::projection::ScopedRoomUseCases::messages`] uses.
pub const MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS: usize = 50;
type SearchCandidatePage = (Vec<ScopedMessageView>, Option<(u64, RoomOperationId)>);

/// Candidates a single [`ScopedRoomUseCases::search_messages`] call may
/// open and inspect, matching [`crate::rooms::search`]'s own
/// `MAX_SEARCHED_MESSAGE_PROJECTIONS`.
const MAX_SCOPED_MESSAGE_SEARCH_INSPECTED_CANDIDATES: usize = 4_096;

/// Normalized haystack bytes a single [`ScopedRoomUseCases::search_messages`]
/// call may accumulate across every candidate it inspects, matching
/// [`crate::rooms::search`]'s own `MAX_NORMALIZED_PROJECTED_TEXT_BYTES`.
const MAX_SCOPED_MESSAGE_SEARCH_NORMALIZED_BYTES: usize = 8 * 1024 * 1024;

/// `blake3::derive_key` context for [`ScopedMessageSearchCursor`]'s own
/// query digest, distinct from [`crate::rooms::search`]'s identically
/// shaped but separately versioned context string -- the two cursors are
/// never interchangeable, so their digests must never collide either.
const SCOPED_MESSAGE_SEARCH_QUERY_DIGEST_CONTEXT: &str = "hub.room-scoped-message-search-query.v1";

/// Opaque resume position for [`ScopedRoomUseCases::search_messages`]
/// paging. Round-trip only: construct nothing directly, pass back exactly
/// what a previous [`ScopedMessageSearchPage::next_cursor`] returned.
/// Carries `room_id`/`channel_id` (so a cursor from one channel's search can
/// never silently page a different one) and a digest of the normalized
/// query that produced it (so a cursor can never silently resume a
/// *different* search) alongside the actual G9 resume position. Unlike
/// [`crate::rooms::search::RoomMessageSearchCursor`], carries no revision:
/// see this module's own doc for why a scoped channel's G9 positions can
/// never go stale under a resume cursor the way a legacy room's
/// `logical_order` can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageSearchCursor {
    room_id: RoomId,
    channel_id: RoomChannelId,
    resume_before: ScopedMessageCursor,
    query_digest: [u8; 32],
}

/// Length of [`ScopedMessageSearchCursor::encode`]'s output: `room_id` (32
/// bytes), `channel_id` (32 bytes), `resume_before`
/// ([`ScopedMessageCursor::ENCODED_BYTES`], 40 bytes), then the 32-byte
/// query digest.
const SCOPED_MESSAGE_SEARCH_CURSOR_BYTES: usize = 32 + 32 + ScopedMessageCursor::ENCODED_BYTES + 32;

impl ScopedMessageSearchCursor {
    /// Length of [`Self::encode`]'s output (ADR 0055 plan slice S7b1b), for
    /// a caller that checks a carried token's size before decoding it --
    /// mirrors [`ScopedMessageCursor::ENCODED_BYTES`].
    pub const ENCODED_BYTES: usize = SCOPED_MESSAGE_SEARCH_CURSOR_BYTES;

    /// This cursor's fixed-size byte form (ADR 0055 plan slice S7b1b), for a
    /// caller that has to carry it across a process boundary and hand it
    /// back unchanged -- the desktop's IPC -- the same shape
    /// [`ScopedMessageCursor::encode`] already gives a message page's own
    /// resume cursor: `room_id` ‖ `channel_id` ‖ `resume_before.encode()` ‖
    /// `query_digest`. Still opaque to that caller: only [`Self::decode`]
    /// reads it, and a forged or tampered cursor still grants nothing --
    /// [`ScopedRoomUseCases::search_messages`] independently re-checks the
    /// room, channel and query digest against its own arguments, and
    /// re-checks this device's current channel access, on every call
    /// regardless of what a cursor claims.
    #[must_use]
    pub fn encode(self) -> [u8; SCOPED_MESSAGE_SEARCH_CURSOR_BYTES] {
        let mut encoded = [0; SCOPED_MESSAGE_SEARCH_CURSOR_BYTES];
        encoded[..32].copy_from_slice(self.room_id.as_bytes());
        encoded[32..64].copy_from_slice(self.channel_id.as_bytes());
        let resume_before_end = 64 + ScopedMessageCursor::ENCODED_BYTES;
        encoded[64..resume_before_end].copy_from_slice(&self.resume_before.encode());
        encoded[resume_before_end..].copy_from_slice(&self.query_digest);
        encoded
    }

    /// Reads back [`Self::encode`]'s output; `None` for any other length.
    /// See [`Self::encode`]'s own doc for why a decoded-but-forged cursor
    /// still grants nothing.
    #[must_use]
    pub fn decode(encoded: &[u8]) -> Option<Self> {
        let encoded: &[u8; SCOPED_MESSAGE_SEARCH_CURSOR_BYTES] = encoded.try_into().ok()?;
        let mut room_id = [0; 32];
        room_id.copy_from_slice(&encoded[..32]);
        let mut channel_id = [0; 32];
        channel_id.copy_from_slice(&encoded[32..64]);
        let resume_before_end = 64 + ScopedMessageCursor::ENCODED_BYTES;
        let resume_before = ScopedMessageCursor::decode(&encoded[64..resume_before_end])?;
        let mut query_digest = [0; 32];
        query_digest.copy_from_slice(&encoded[resume_before_end..]);
        Some(Self {
            room_id: RoomId::from_bytes(room_id),
            channel_id: RoomChannelId::from_bytes(channel_id),
            resume_before,
            query_digest,
        })
    }
}

/// One [`ScopedRoomUseCases::search_messages`] page: `results` newest
/// first, the same [`ScopedMessageView`] values
/// [`super::projection::ScopedRoomUseCases::messages`] itself returns, so a
/// UI renders a search hit exactly like an ordinary message. `next_cursor`
/// is `Some` iff this call stopped (a work bound or `limit`) while strictly
/// older candidates still remained locally -- never a promise that an older
/// *match* remains, only that older candidates do; the caller simply asks
/// again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageSearchPage {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub results: Vec<ScopedMessageView>,
    pub next_cursor: Option<ScopedMessageSearchCursor>,
}

/// Typed errors for [`ScopedRoomUseCases::search_messages`].
#[derive(Debug, thiserror::Error)]
pub enum ScopedMessageSearchError {
    /// The raw query is empty or over 256 bytes, contains a C0/C1 control
    /// character (including a tab or newline), or normalizes
    /// ([`normalize_search_text`]) to an empty or over-1024-byte string
    /// (an all-whitespace query, for instance).
    #[error("scoped message search query is invalid")]
    InvalidQuery,
    /// `cursor` was issued for a different `room_id`/`channel_id`.
    #[error("scoped message search cursor belongs to another room or channel")]
    CursorScopeMismatch,
    /// `cursor` was issued for a different (normalized) query.
    #[error("scoped message search cursor belongs to another query")]
    CursorQueryMismatch,
    #[error(transparent)]
    Projection(#[from] ScopedProjectionError),
}

impl ScopedRoomUseCases {
    /// Searches `channel_id` for admitted, currently-visible messages whose
    /// current text or an attachment's file name contains `query`
    /// (case/accent-insensitive, [`normalize_search_text`]), newest first.
    ///
    /// Requires the same current `CHANNEL_ACCESS_GRANTED` this channel's
    /// own [`super::projection::ScopedRoomUseCases::messages`] requires,
    /// surfaced identically ([`super::ScopedRoomError::NoChannelAccess`],
    /// wrapped in [`ScopedProjectionError::Room`] then
    /// [`ScopedMessageSearchError::Projection`]). `limit` is clamped into
    /// `1..=`[`MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS`], never rejected.
    ///
    /// A candidate this device cannot currently decrypt
    /// ([`ScopedMessageContent::KeyPending`]/[`ScopedMessageContent::ContentPending`]),
    /// or whose plaintext does not parse
    /// ([`ScopedMessageContent::Malformed`]), or that has been deleted
    /// ([`ScopedMessageContent::Deleted`]), is skipped silently -- it still
    /// counts toward this call's own work bounds, but can never match and
    /// never errors the page. See this module's own doc for the full
    /// matching rule, the two per-call work bounds, and exactly what the
    /// resume cursor carries.
    pub fn search_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        query: &str,
        cursor: Option<ScopedMessageSearchCursor>,
        limit: usize,
    ) -> Result<ScopedMessageSearchPage, ScopedMessageSearchError> {
        let normalized_query = validate_search_query(query)?;
        let query_digest = blake3::derive_key(
            SCOPED_MESSAGE_SEARCH_QUERY_DIGEST_CONTEXT,
            normalized_query.as_bytes(),
        );
        if let Some(cursor) = cursor {
            if cursor.room_id != room_id || cursor.channel_id != channel_id {
                return Err(ScopedMessageSearchError::CursorScopeMismatch);
            }
            if cursor.query_digest != query_digest {
                return Err(ScopedMessageSearchError::CursorQueryMismatch);
            }
        }

        // ADR 0055 plan slice S46e: candidates come from the content index
        // (design section 7), never a content fold; only access, whether
        // the channel is live and history entitlement stay governance.
        let local_account_id = self
            .local_account_id()
            .map_err(ScopedProjectionError::from)?;
        let state = governance::state(&self.app, room_id).map_err(ScopedProjectionError::from)?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Err(
                ScopedProjectionError::from(ScopedRoomError::NoChannelAccess {
                    room_id,
                    channel_id,
                    account_id: local_account_id,
                })
                .into(),
            );
        }
        // ADR 0055 plan slice S41c: a deleted channel is never searched.
        channel_settings::require_live_channel(&state, channel_id)
            .map_err(ScopedProjectionError::from)?;
        // The hidden expressions channel is not a search surface.
        if state
            .channel(channel_id)
            .is_some_and(|channel| channel.expressions)
        {
            return Err(
                ScopedProjectionError::from(ScopedRoomError::NoChannelAccess {
                    room_id,
                    channel_id,
                    account_id: local_account_id,
                })
                .into(),
            );
        }
        let history = state
            .channel_history(local_account_id, channel_id)
            .ok_or_else(|| {
                ScopedProjectionError::from(ScopedRoomError::NoChannelAccess {
                    room_id,
                    channel_id,
                    account_id: local_account_id,
                })
            })?;

        index::ensure_index_ready(&self.app, room_id).map_err(ScopedProjectionError::from)?;
        let before_position = cursor.map(|cursor| {
            (
                cursor.resume_before.created_at_ms(),
                cursor.resume_before.operation_id(),
            )
        });
        // `timeline_scan`'s own bound (design section 7) already caps how
        // much this call ever fetches at
        // `MAX_SCOPED_MESSAGE_SEARCH_INSPECTED_CANDIDATES`; `beyond_fetched`
        // is this call's own resume position for anything **older than the
        // whole fetched window** -- distinct from `scan_search_candidates`'s
        // own resume position for stopping partway *through* it (see below).
        let (candidates, beyond_fetched) = self
            .timeline_scan(
                room_id,
                channel_id,
                history,
                before_position,
                MAX_SCOPED_MESSAGE_SEARCH_INSPECTED_CANDIDATES,
            )
            .map_err(ScopedProjectionError::from)?;

        let limit = limit.clamp(1, MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS);
        // Test round 1, T34: a message waiting for review is a candidate only
        // for its author and a reviewer, and every candidate matches on its
        // masked text.
        let reader = self
            .held_reader(&state)
            .map_err(ScopedProjectionError::from)?;
        let (mut results, next_within_fetched) = scan_search_candidates(
            &candidates,
            candidates.len(),
            MAX_SCOPED_MESSAGE_SEARCH_INSPECTED_CANDIDATES,
            MAX_SCOPED_MESSAGE_SEARCH_NORMALIZED_BYTES,
            limit,
            &normalized_query,
            |operation_id| {
                // `timeline_scan` just read this exact position from the same
                // index, so `resolve_message` finding nothing here is a
                // benign race with a concurrent admission (the row lost
                // effect, or its create vanished outright, between the scan
                // and this call), never corrupt data -- skipped silently,
                // like any other candidate this device cannot currently
                // show, rather than failing the whole page.
                let Some(message) = self
                    .resolve_message(room_id, channel_id, operation_id)
                    .map_err(ScopedProjectionError::from)?
                else {
                    return Ok(None);
                };
                let created = [&message.create];
                let deliveries =
                    ScopedDeliveryWatermarks::load(self.app.store(), local_account_id, created)
                        .map_err(ScopedProjectionError::from)?;
                let delivery = deliveries.delivery(&message.create);
                self.open_scoped_message_view(device, room_id, channel_id, &message, delivery)
                    .map(|view| reader.shows(&view).then_some(view))
            },
        )?;
        // ADR 0055 plan slice S42c: a result shows its reactions and pinned
        // flag exactly as the channel's own page does.
        self.mark_message_views(device, room_id, channel_id, &state, &mut results)
            .map_err(ScopedProjectionError::from)?;

        // A resume point *within* the fetched window wins when there is one
        // (candidates this call never even inspected yet); only once that
        // whole window is exhausted does whatever lies beyond it matter.
        let next_position = next_within_fetched.or(beyond_fetched);
        let next_cursor =
            next_position.map(|(created_at_ms, operation_id)| ScopedMessageSearchCursor {
                room_id,
                channel_id,
                resume_before: ScopedMessageCursor::new(created_at_ms, operation_id),
                query_digest,
            });

        Ok(ScopedMessageSearchPage {
            room_id,
            channel_id,
            results,
            next_cursor,
        })
    }
}

/// Scans `candidates` (G9-ascending `(created_at_ms, operation_id)`
/// positions) from index `end` backwards -- newest first -- opening each
/// with `open` and matching its normalized text/attachment names against
/// `normalized_query`, until `limit` matches are collected or either work
/// bound (`max_inspected`/`max_bytes`) is reached. A private, bounds-as-
/// parameters scan (rather than the real constants baked in directly) so
/// [`super::search_tests`] can prove the two work bounds' own
/// stopping/resume behaviour with tiny values and a handful of real
/// messages, instead of authoring thousands of them; see this module's own
/// doc for how [`ScopedRoomUseCases::search_messages`] itself drives this
/// same function with the real bounds.
///
/// `open` returns `Ok(None)` for a candidate that no longer resolves --
/// review round 1: a benign race between this scan and the position's
/// resolution, never corrupt data -- which counts as inspected, contributes
/// no bytes and never matches, exactly like a candidate `open` did resolve
/// but whose content is not currently `Available`
/// ([`search_candidate_outcome`]'s own `matched: false` for those); it never
/// fails the whole call.
///
/// Always inspects at least one candidate when `end != 0` (callers pass
/// `limit >= 1` and `max_inspected >= 1`): the byte bound only stops a call
/// *after* its first candidate, never before it. That is what keeps a
/// resume cursor from ever looping: a call that finds older candidates
/// always leaves `end` strictly smaller than it started.
///
/// Returns the matches found (newest first) and, iff candidates strictly
/// older than the last one actually inspected remain, that last
/// candidate's own G9 position to resume strictly before.
pub(super) fn scan_search_candidates(
    candidates: &[(u64, RoomOperationId)],
    mut end: usize,
    max_inspected: usize,
    max_bytes: usize,
    limit: usize,
    normalized_query: &str,
    mut open: impl FnMut(RoomOperationId) -> Result<Option<ScopedMessageView>, ScopedProjectionError>,
) -> Result<SearchCandidatePage, ScopedProjectionError> {
    let mut inspected = 0_usize;
    let mut normalized_bytes = 0_usize;
    let mut results = Vec::new();
    while end != 0 && inspected < max_inspected && results.len() < limit {
        let index = end - 1;
        let (_, operation_id) = candidates[index];
        let opened = open(operation_id)?;
        let outcome = opened
            .as_ref()
            .map(|view| search_candidate_outcome(view, normalized_query))
            .unwrap_or(SearchCandidateOutcome {
                matched: false,
                normalized_bytes: 0,
            });
        if inspected > 0
            && normalized_bytes
                .checked_add(outcome.normalized_bytes)
                .is_none_or(|total| total > max_bytes)
        {
            break;
        }
        normalized_bytes += outcome.normalized_bytes;
        end = index;
        inspected += 1;
        if outcome.matched {
            results.push(opened.expect("a match implies open resolved a view"));
        }
    }
    let next = (end != 0).then(|| candidates[end]);
    Ok((results, next))
}

/// One [`scan_search_candidates`]-opened candidate's search-relevant facts.
/// `normalized_bytes` is always `0` for anything but
/// [`ScopedMessageContent::Available`] -- nothing to normalize for a
/// deleted, pending or malformed message, though the caller still counts it
/// as inspected.
struct SearchCandidateOutcome {
    matched: bool,
    normalized_bytes: usize,
}

/// Matches `view`'s current text and every attachment's file name,
/// independently, against `normalized_query` (already normalized by the
/// caller) -- see this module's own doc for the exact matching rule.
fn search_candidate_outcome(
    view: &ScopedMessageView,
    normalized_query: &str,
) -> SearchCandidateOutcome {
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = &view.content
    else {
        return SearchCandidateOutcome {
            matched: false,
            normalized_bytes: 0,
        };
    };
    let mut normalized_bytes = 0_usize;
    let mut matched = false;
    if let Some(text) = text {
        let normalized = normalize_search_text(text);
        normalized_bytes += normalized.len();
        matched |= normalized.contains(normalized_query);
    }
    for attachment in attachments {
        let normalized = normalize_search_text(&attachment.file_name);
        normalized_bytes += normalized.len();
        matched |= normalized.contains(normalized_query);
    }
    SearchCandidateOutcome {
        matched,
        normalized_bytes,
    }
}

/// Validates and normalizes a raw search query: `query` itself must be
/// 1..=256 bytes and free of C0/C1 control characters (`is_disallowed_query_control`,
/// the same set [`crate::rooms::search`] rejects -- this rejects a tab or
/// newline in a query too), and its normalized form
/// ([`normalize_search_text`]) must be non-empty and at most 1024 bytes (an
/// all-whitespace query normalizes to empty and is rejected here).
fn validate_search_query(query: &str) -> Result<String, ScopedMessageSearchError> {
    if !(1..=256).contains(&query.len()) {
        return Err(ScopedMessageSearchError::InvalidQuery);
    }
    if query.chars().any(is_disallowed_query_control) {
        return Err(ScopedMessageSearchError::InvalidQuery);
    }
    let normalized = normalize_search_text(query);
    if !(1..=1024).contains(&normalized.len()) {
        return Err(ScopedMessageSearchError::InvalidQuery);
    }
    Ok(normalized)
}

fn is_disallowed_query_control(character: char) -> bool {
    matches!(character, '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}')
}

/// Normalizes `text` for matching (ADR 0055 plan slice S22): Unicode NFKD
/// decomposition, drop every combining mark, lowercase, then collapse
/// whitespace to single ASCII spaces (so leading/trailing whitespace
/// disappears too). The one function used for both the query and every
/// candidate's own text/attachment-name haystack, so the two normalize
/// identically -- case- and accent-insensitively: "istanbul" finds
/// "İstanbul", "cafe" finds "Café", "HELLO" finds "hello". `pub(super)` so
/// [`super::search_tests`] can exercise it directly.
pub(super) fn normalize_search_text(text: &str) -> String {
    text.nfkd()
        .filter(|character| !is_combining_mark(*character))
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
