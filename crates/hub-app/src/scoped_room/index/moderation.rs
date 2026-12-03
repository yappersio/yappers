//! P-MODERATION-SCALE: the content index's read of a Space's moderation.
//!
//! A listed create a moderation rule covers (`hub_room::content_moderation`)
//! shows nowhere: [`IndexBatch::listing`] reads it as not shown and
//! [`ScopedRoomUseCases::resolve_message_in_state`] as stored without
//! effect, so pages, single views, pins, search, replies, unread counts and
//! attachment liveness all leave it out alike.
//!
//! # Author rows
//!
//! The rate limit and slow mode read an author's previous creates in a
//! channel by signed time, merged across its devices. Beside each listed
//! create's timeline row the index keeps a second timeline row under the
//! author's own pseudo-topic of the channel ([`author_topic`]): a BLAKE3
//! derive-key of the channel's topic and the account, which no gossip topic
//! can equal. They are written and dropped with the timeline row, so a
//! rebuild writes them too; content stored before them has none, which the
//! rules read as no previous create (the proposal's migration: "the rows
//! fill as content is admitted"). Reading the latest few is a handful of
//! reverse point reads, however busy the channel.

use std::cell::RefCell;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    ids::ChannelObjectCommitmentDigest,
    limits::{SPACE_MESSAGE_RATE_LIMIT_CREATES, SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS},
    room_permissions::RoomPermissions,
};
use hub_room::{
    LanePosition, MODERATION_EXEMPT, ModerationCover, NEWCOMER_PROBATION_MS, lane_holds_at,
    lane_role_holds_at, over_rate_limit, within_new_member_wait, within_newcomer_probation,
    within_slow_mode,
};
use hub_store::message_payload_refs_key;

use super::*;

/// The derive-key context of an author's pseudo-topic (see the module doc).
const AUTHOR_TOPIC_CONTEXT: &str = "hub.room-scoped-author-timeline.v1";

/// The pseudo-topic `account_id`'s listed creates in the channel `topic`
/// names are kept under a second time (see the module doc).
pub(in crate::scoped_room) fn author_topic(
    topic: RoomScopeId,
    account_id: AccountId,
) -> RoomScopeId {
    let mut hasher = blake3::Hasher::new_derive_key(AUTHOR_TOPIC_CONTEXT);
    hasher.update(topic.as_bytes());
    hasher.update(account_id.as_bytes());
    RoomScopeId::from_bytes(*hasher.finalize().as_bytes())
}

/// The derive-key context of an author's edit pseudo-topic (Space flood #1).
const AUTHOR_EDIT_TOPIC_CONTEXT: &str = "hub.room-scoped-author-edits.v1";

/// The pseudo-topic `account_id`'s stored edits in the channel `topic` are
/// kept under by signed time (Space flood #1): what the rate rule reads for
/// edits, as [`author_topic`] is for creates.
pub(in crate::scoped_room) fn author_edit_topic(
    topic: RoomScopeId,
    account_id: AccountId,
) -> RoomScopeId {
    let mut hasher = blake3::Hasher::new_derive_key(AUTHOR_EDIT_TOPIC_CONTEXT);
    hasher.update(topic.as_bytes());
    hasher.update(account_id.as_bytes());
    RoomScopeId::from_bytes(*hasher.finalize().as_bytes())
}

/// The signed times of `account_id`'s stored edits in the channel `topic`
/// at or after `floor_ms`, newest first, at most `limit`, read from the
/// committed index: what an honest editor paces its next edit by.
pub(in crate::scoped_room) fn author_edits_since(
    store: &Store,
    topic: RoomScopeId,
    account_id: AccountId,
    floor_ms: u64,
    limit: usize,
) -> Result<Vec<u64>, ScopedRoomError> {
    let author = author_edit_topic(topic, account_id);
    let floor = timeline_key(author, floor_ms, RoomOperationId::from_bytes(ZERO_ID));
    let ceiling = timeline_key(author, u64::MAX, RoomOperationId::from_bytes(MAX_ID));
    store
        .room_scoped_index_range_reverse(Table::Timeline, &floor, &ceiling, limit)?
        .iter()
        .map(|(key, _)| timeline_position(key).map(|(created_at_ms, _)| created_at_ms))
        .collect()
}

/// Whether `account_id` is exempt from the rate limit, slow mode and the
/// new-member wait in `state` now (decision D5): it holds
/// `delete_others_messages` or `moderate_messages`, as the owner holds every
/// bit. What an honest client paces its next message by; a stored create is
/// judged where it rests instead ([`IndexBatch::exempt_at`]).
pub(in crate::scoped_room) fn pacing_exempt(
    state: &GovernanceState,
    account_id: AccountId,
) -> bool {
    state
        .permission_of(account_id)
        .is_some_and(|held| held.intersection(MODERATION_EXEMPT) != RoomPermissions::NONE)
}

/// AutoMod (2026-11-27): the timeline position -- signed time and create id
/// -- and the author of the message `operation_id` of `room_id`, a create
/// or an edit of one, when this device stores it.
pub(in crate::scoped_room) fn message_position(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Result<Option<(u64, RoomOperationId, AccountId)>, ScopedRoomError> {
    let batch = IndexBatch::new(app, room_id);
    let Some(row) = batch.content(operation_id)? else {
        return Ok(None);
    };
    let (create_id, create) = match (row.kind, row.target) {
        (ContentKind::Create, _) => (operation_id, row),
        (ContentKind::Edit, Some(target)) => match batch.content(target)? {
            Some(create) if create.kind == ContentKind::Create => (target, create),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some((
        create.created_at_ms,
        create_id,
        create.chain.lane.account_id,
    )))
}

/// AutoMod: the timeline positions of `account_id`'s listed creates in the
/// channel `topic` signed at or after `floor_ms` and before the position
/// `before`, newest first, at most `limit`: one ranged read of the author's
/// own timeline rows, whatever the channel holds.
pub(in crate::scoped_room) fn author_positions_before(
    store: &Store,
    topic: RoomScopeId,
    account_id: AccountId,
    before_position: TimelinePosition,
    floor_ms: u64,
    limit: usize,
) -> Result<Vec<TimelinePosition>, ScopedRoomError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let author = author_topic(topic, account_id);
    let floor = timeline_key(author, floor_ms, RoomOperationId::from_bytes(ZERO_ID));
    let (created_at_ms, operation_id) = before_position;
    let ceiling = before(&timeline_key(author, created_at_ms, operation_id));
    if ceiling.as_slice() < floor.as_slice() {
        return Ok(Vec::new());
    }
    store
        .room_scoped_index_range_reverse(Table::Timeline, &floor, &ceiling, limit)?
        .iter()
        .map(|(key, _)| timeline_position(key))
        .collect()
}

/// The signed times of `account_id`'s listed creates in the channel `topic`
/// at or after `floor_ms` and strictly before `before`, newest first, at
/// most `limit`, read from the committed index.
pub(in crate::scoped_room) fn author_creates_before(
    store: &Store,
    topic: RoomScopeId,
    account_id: AccountId,
    before_position: Option<TimelinePosition>,
    floor_ms: u64,
    limit: usize,
) -> Result<Vec<u64>, ScopedRoomError> {
    let author = author_topic(topic, account_id);
    let floor = timeline_key(author, floor_ms, RoomOperationId::from_bytes(ZERO_ID));
    let ceiling = match before_position {
        Some((created_at_ms, operation_id)) => {
            before(&timeline_key(author, created_at_ms, operation_id))
        }
        None => timeline_key(author, u64::MAX, RoomOperationId::from_bytes(MAX_ID)).to_vec(),
    };
    if ceiling.as_slice() < floor.as_slice() {
        return Ok(Vec::new());
    }
    store
        .room_scoped_index_range_reverse(Table::Timeline, &floor, &ceiling, limit)?
        .iter()
        .map(|(key, _)| timeline_position(key).map(|(created_at_ms, _)| created_at_ms))
        .collect()
}

/// When the stored writer-lane operation `operation_id` of `room_id` was
/// signed, if this device stores it: what an honest author's next lane
/// operation is signed no earlier than.
pub(in crate::scoped_room) fn content_created_at(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Result<Option<u64>, ScopedRoomError> {
    Ok(IndexBatch::new(app, room_id)
        .content(operation_id)?
        .map(|row| row.created_at_ms))
}

/// The same signed-position probation used by readers, also before authoring content.
pub(in crate::scoped_room) fn newcomer_until_at(
    app: &HubApp,
    room_id: RoomId,
    position: LanePosition,
    created_at_ms: u64,
) -> Result<Option<u64>, ScopedRoomError> {
    IndexBatch::new(app, room_id).newcomer_until_at(position, created_at_ms)
}

/// Edits retain the original create's reader-visible newcomer judgment.
pub(in crate::scoped_room) fn newcomer_until_for_create(
    app: &HubApp,
    room_id: RoomId,
    create: RoomOperationId,
) -> Result<Option<u64>, ScopedRoomError> {
    let mut batch = IndexBatch::new(app, room_id);
    let row = batch
        .content(create)?
        .ok_or(ScopedRoomError::Pending { missing: 1 })?;
    batch.newcomer_until_at(row.chain.lane.at(row.seq), row.created_at_ms)
}

impl IndexBatch<'_> {
    /// Puts or drops `row`'s author row beside its timeline row in `topic`,
    /// for the create `operation_id` (see the module doc).
    pub(super) fn write_author_row(
        &mut self,
        topic: RoomScopeId,
        operation_id: RoomOperationId,
        row: &ContentRow,
        listed: bool,
    ) {
        let key = timeline_key(
            author_topic(topic, row.chain.lane.account_id),
            row.created_at_ms,
            operation_id,
        );
        if listed {
            self.rows.put(Table::Timeline, &key, Vec::new());
        } else {
            self.rows.delete(Table::Timeline, &key);
        }
    }

    /// Puts `row`'s author edit row for the stored edit `operation_id`
    /// (Space flood #1, [`author_edit_topic`]).
    pub(super) fn write_author_edit_row(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<(), ScopedRoomError> {
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        let key = timeline_key(
            author_edit_topic(topic, row.chain.lane.account_id),
            row.created_at_ms,
            operation_id,
        );
        self.rows.put(Table::Timeline, &key, Vec::new());
        Ok(())
    }

    /// Space flood #1: whether the stored edit `operation_id` is over the
    /// per-author rate limit (decision D3) its creates keep: its author's
    /// [`SPACE_MESSAGE_RATE_LIMIT_CREATES`] previous edits in the channel,
    /// merged across its devices by signed time, all lie within
    /// [`SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`] before it, and its author is
    /// not exempt where it rests -- or (external B8, CLK-A3) its author's
    /// timeout covers it, judged as a create's is: by the edit's signed time,
    /// or by its lane's anchor holding the timeout. Such an edit has no
    /// effect: the message shows as if it were not there. One ranged read; a
    /// pure function of the stored edits and governance, so every device
    /// holding them agrees.
    pub(in crate::scoped_room) fn edit_paced(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        if self.rows.mirror.is_some() {
            return Ok(false);
        }
        let Some(row) = self.content(operation_id)? else {
            return Ok(false);
        };
        let state = self.state()?;
        let account_id = row.chain.lane.account_id;
        let heads = self.anchor_at(&row)?;
        if !state.moderation().timeouts_of(account_id).is_empty() {
            let (app, room_id) = (self.app, self.room_id);
            let timeout =
                state
                    .moderation()
                    .timeout_covering(account_id, row.created_at_ms, |timeout| {
                        governance::anchor_holds(app, room_id, &heads, timeout)
                    })?;
            if timeout.is_some() {
                return Ok(true);
            }
        }
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        let author = author_edit_topic(topic, account_id);
        let floor = timeline_key(
            author,
            row.created_at_ms
                .saturating_sub(SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS),
            RoomOperationId::from_bytes(ZERO_ID),
        );
        let mut ceiling = before(&timeline_key(author, row.created_at_ms, operation_id));
        let mut previous = Vec::with_capacity(SPACE_MESSAGE_RATE_LIMIT_CREATES);
        while previous.len() < SPACE_MESSAGE_RATE_LIMIT_CREATES
            && ceiling.as_slice() >= floor.as_slice()
        {
            let Some((key, _)) = self.rows.last(Table::Timeline, &floor, &ceiling)? else {
                break;
            };
            previous.push(timeline_position(&key)?.0);
            ceiling = before(&key);
        }
        if !over_rate_limit(row.created_at_ms, &previous) {
            return Ok(false);
        }
        Ok(!self.exempt_at(&row, &heads, &state)?)
    }

    /// The signed times of the listed creates of `row`'s author in its
    /// channel before the create `operation_id` it stores, newest first,
    /// at or after `floor_ms`, at most `limit`: one reverse point read each,
    /// under this batch's writes.
    fn previous_creates(
        &self,
        operation_id: RoomOperationId,
        row: &ContentRow,
        floor_ms: u64,
        limit: usize,
    ) -> Result<Vec<u64>, ScopedRoomError> {
        let topic = channel_topic(self.room_id, row.chain.lane.channel_id)?;
        let author = author_topic(topic, row.chain.lane.account_id);
        let floor = timeline_key(author, floor_ms, RoomOperationId::from_bytes(ZERO_ID));
        let mut ceiling = before(&timeline_key(author, row.created_at_ms, operation_id));
        let mut times = Vec::with_capacity(limit);
        while times.len() < limit && ceiling.as_slice() >= floor.as_slice() {
            let Some((key, _)) = self.rows.last(Table::Timeline, &floor, &ceiling)? else {
                break;
            };
            times.push(timeline_position(&key)?.0);
            ceiling = before(&key);
        }
        Ok(times)
    }

    /// The heads of the anchor in force at `row`'s lane position: its
    /// chain's latest `ANCHORED` or `OPENED` anchor at or below it.
    fn anchor_at(&self, row: &ContentRow) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        self.anchor_for(row.chain.lane.at(row.seq))
    }

    /// The heads of the anchor in force at `position`. A position no anchor
    /// covers has no effect (the content judge's `Unanchored`), so content
    /// read here has one; while its re-judgment is still due it reads as
    /// naming no head, which holds nothing: nothing exempts it, every purge
    /// of its author covers it, and it rests on no epoch announcement.
    pub(super) fn anchor_for(
        &self,
        position: LanePosition,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let chain = IndexChain::of(self.room_id, position.chain)?;
        let (start, _) = chain.positions(0, 0);
        let end = chain.position_key(position.author_seq, RoomOperationId::from_bytes(MAX_ID));
        Ok(self
            .rows
            .last(Table::LaneAnchors, &start, &end)?
            .map(|(_, value)| decode_canonical_body::<RoomScopedAnchor>(&value))
            .transpose()?
            .as_ref()
            .map(anchor_heads)
            .unwrap_or_default())
    }

    /// Whether the author of the create stored as `row`, under the anchor
    /// naming `heads`, was exempt from pacing where it rests (decision D5,
    /// `hub_room::lane_holds_at`): a later demotion leaves an earlier burst
    /// shown, and a later promotion leaves an earlier paced create hidden.
    /// A source counts when the lane's anchor there holds it. An account
    /// that never held an exempting bit costs no more than a look at its
    /// grants.
    fn exempt_at(
        &mut self,
        row: &ContentRow,
        heads: &[RoomOperationId],
        state: &GovernanceState,
    ) -> Result<bool, ScopedRoomError> {
        self.held_at(
            row.chain.lane.at(row.seq),
            heads,
            state,
            MODERATION_EXEMPT,
            false,
        )
    }

    /// Whether the author of the create stored as `row` held any of `bits`
    /// where it rests, as [`Self::exempt_at`] judges; with `roles_only`
    /// through an explicitly assigned role alone (#56,
    /// `hub_room::lane_role_holds_at`).
    fn held_at(
        &mut self,
        position: LanePosition,
        heads: &[RoomOperationId],
        state: &GovernanceState,
        bits: RoomPermissions,
        roles_only: bool,
    ) -> Result<bool, ScopedRoomError> {
        let lane = &position.chain;
        let owner = state.owner() == Some((lane.account_id, lane.membership));
        let ever = |had: RoomPermissions| had.intersection(bits) != RoomPermissions::NONE;
        let held_ever = (!roles_only && (owner || ever(state.everyone_permissions().had)))
            || state
                .incarnation_grants(lane.account_id, lane.membership)
                .any(|grant| (!roles_only || grant.role_id.is_some()) && ever(grant.had));
        if !held_ever {
            return Ok(false);
        }
        let anchors = self.chain_anchors(&IndexChain::of(self.room_id, *lane)?, state)?;
        let failure = RefCell::new(None);
        let (app, room_id) = (self.app, self.room_id);
        let source_held = |source: RoomOperationId| {
            governance::anchor_holds(app, room_id, heads, source).unwrap_or_else(|error| {
                failure.borrow_mut().get_or_insert(error);
                false
            })
        };
        let held = if roles_only {
            lane_role_holds_at(state, &anchors, &position, bits, source_held)
        } else {
            lane_holds_at(state, &anchors, &position, bits, source_held)
        };
        match failure.into_inner() {
            Some(error) => Err(error),
            None => Ok(held),
        }
    }

    /// When the predecessor of the operation `operation_id`, stored as
    /// `row`, was signed, if this device stores it.
    fn predecessor_time(
        &self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let Some(position) = self.rows.get(
            Table::ChainPositions,
            &row.chain.position_key(row.seq, operation_id),
        )?
        else {
            return Ok(None);
        };
        let (_, previous) = decode_position(&position)?;
        let Some(previous) = previous else {
            return Ok(None);
        };
        Ok(self
            .content(previous)?
            .map(|previous| previous.created_at_ms))
    }

    fn pacing_at(
        &mut self,
        position: LanePosition,
        created: u64,
    ) -> Result<(u32, u32), ScopedRoomError> {
        let state = self.state()?;
        let rules = state.moderation();
        let channel = position.chain.channel_id;
        if rules.pacing_versions(channel).next().is_none() {
            return Ok((0, 0));
        }
        let current = (
            rules.slow_mode_seconds(channel),
            rules.new_member_wait_minutes(),
        );
        let chain = IndexChain::of(self.room_id, position.chain)?;
        let (start, _) = chain.positions(0, 0);
        let end = chain.position_key(position.author_seq, RoomOperationId::from_bytes(MAX_ID));
        let Some((key, value)) = self.rows.last(Table::LaneAnchors, &start, &end)? else {
            return Ok((
                rules.slow_mode_seconds_at(channel, created),
                rules.new_member_wait_minutes_at(created),
            ));
        };
        let (_, anchor_id) = position_of(&key)?;
        let anchored = self.content(anchor_id)?.ok_or_else(corrupt)?.created_at_ms;
        if !super::super::moderation::anchor_is_fresh(created, anchored) {
            return Ok(current);
        }
        let anchor = decode_canonical_body::<RoomScopedAnchor>(&value)?;
        let heads = anchor_heads(&anchor);
        for version in rules.pacing_versions(channel) {
            if super::super::moderation::omitted_rule_is_stale(created, version.created_at_ms)
                && !governance::anchor_holds(self.app, self.room_id, &heads, version.operation_id)?
            {
                return Ok(current);
            }
        }
        use hub_core::room_scoped_governance::{ChannelField, SpaceField, SubjectKey};
        let subjects = [
            SubjectKey::ChannelField {
                channel_id: channel,
                field: ChannelField::SlowMode,
            },
            SubjectKey::SpaceField(SpaceField::NewMemberWait),
        ];
        let records = governance::records_at(self.app, self.room_id, &heads, &subjects)?;
        Ok(rules.pacing_values(channel, &records))
    }

    /// 6e E3: whether the create stored as `row` was signed while its author
    /// was a newcomer on probation (`super::super::probation`): within a day
    /// of its incarnation's join, under the new-member wait at its causal
    /// position, and not exempt where its lane rests -- judged at the
    /// create's own position, never by current state.
    pub(super) fn newcomer_at(&mut self, row: &ContentRow) -> Result<bool, ScopedRoomError> {
        if self.rows.mirror.is_some() {
            return Ok(false);
        }
        Ok(self
            .newcomer_until_at(row.chain.lane.at(row.seq), row.created_at_ms)?
            .is_some())
    }

    fn newcomer_until_at(
        &mut self,
        position: LanePosition,
        created_at_ms: u64,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let state = self.state()?;
        let (_, minutes) = self.pacing_at(position, created_at_ms)?;
        let Some(joined) = state.joined_at(position.chain.membership) else {
            return Ok(None);
        };
        if !within_newcomer_probation(created_at_ms, joined, minutes) {
            return Ok(None);
        }
        let heads = self.anchor_for(position)?;
        if self.held_at(position, &heads, &state, MODERATION_EXEMPT, false)? {
            return Ok(None);
        }
        // Explicit attach_files roles vouch only where this lane position holds them.
        let vouched = self.held_at(
            position,
            &heads,
            &state,
            RoomPermissions::ATTACH_FILES,
            true,
        )?;
        Ok((!vouched).then_some(joined.saturating_add(NEWCOMER_PROBATION_MS)))
    }

    /// Why the listed create `operation_id`, stored as `row`, has no effect
    /// under the Space's moderation, if it has none (see the module doc and
    /// `hub_room::content_moderation`): a few point reads, none at all for a
    /// Space without moderation records beyond the lane's anchor, its
    /// predecessor and its author's last creates.
    pub(super) fn moderation_cover(
        &mut self,
        operation_id: RoomOperationId,
        row: &ContentRow,
    ) -> Result<Option<ModerationCover>, ScopedRoomError> {
        // An inactive mirror read holds no author rows to read.
        if self.rows.mirror.is_some() {
            return Ok(None);
        }
        let state = self.state()?;
        let moderation = state.moderation();
        let lane = &row.chain.lane;
        let heads = self.anchor_at(row)?;
        if !moderation.purges_of(lane.account_id).is_empty() {
            let (app, room_id) = (self.app, self.room_id);
            let purge = moderation.purge_covering(lane.account_id, row.created_at_ms, |purge| {
                governance::anchor_holds(app, room_id, &heads, purge)
            })?;
            if let Some(purge) = purge {
                return Ok(Some(ModerationCover::Purged(purge)));
            }
        }
        if !moderation.timeouts_of(lane.account_id).is_empty() {
            let (app, room_id) = (self.app, self.room_id);
            let timeout =
                moderation.timeout_covering(lane.account_id, row.created_at_ms, |timeout| {
                    governance::anchor_holds(app, room_id, &heads, timeout)
                })?;
            if let Some(timeout) = timeout {
                return Ok(Some(ModerationCover::TimedOut(timeout)));
            }
        }
        if let Some(prune) = moderation.prune_covering(
            lane.channel_id,
            operation_id,
            lane.account_id,
            row.created_at_ms,
        ) {
            return Ok(Some(ModerationCover::Pruned(prune)));
        }
        // Moderators are exempt from the pacing rules, as from slow mode
        // (decision D5).
        #[cfg(test)]
        let exempt = self.app.scoped_room_runtime.index_knobs().paces_freely()
            || self.exempt_at(row, &heads, &state)?;
        #[cfg(not(test))]
        let exempt = self.exempt_at(row, &heads, &state)?;
        if !exempt {
            if self
                .predecessor_time(operation_id, row)?
                .is_some_and(|previous| row.created_at_ms < previous)
            {
                return Ok(Some(ModerationCover::LaneTimeBackwards));
            }
            let floor = row
                .created_at_ms
                .saturating_sub(SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS);
            let previous =
                self.previous_creates(operation_id, row, floor, SPACE_MESSAGE_RATE_LIMIT_CREATES)?;
            if over_rate_limit(row.created_at_ms, &previous) {
                return Ok(Some(ModerationCover::RateLimited));
            }
        }
        if exempt || !moderation.has_pacing_settings() {
            return self.onboarding_cover(row, &heads, &state);
        }
        let (seconds, minutes) = self.pacing_at(lane.at(row.seq), row.created_at_ms)?;
        if seconds > 0 {
            let previous = self.previous_creates(operation_id, row, 0, 1)?;
            if within_slow_mode(row.created_at_ms, previous.first().copied(), seconds) {
                return Ok(Some(ModerationCover::SlowMode));
            }
        }
        if minutes > 0
            && let Some(joined_at_ms) = state.joined_at(lane.membership)
            && within_new_member_wait(row.created_at_ms, joined_at_ms, minutes)
        {
            return Ok(Some(ModerationCover::NewMemberWait));
        }
        self.onboarding_cover(row, &heads, &state)
    }

    /// Space onboarding: a create of a membership the gate held when it was
    /// signed -- by the onboarding version in force at its signed time or
    /// its anchor ([`hub_room::SpaceModeration::onboarding_for`]) and the
    /// incarnation's acceptances -- has no effect, unless its author held
    /// `manage_space` where it rests (the owner and Admins always do). Read
    /// last, so every other rule covers first: only content the gate alone
    /// covers keeps its object ([`Self::object_moderated`]), so an acceptance
    /// arriving after the content shows it.
    fn onboarding_cover(
        &mut self,
        row: &ContentRow,
        heads: &[RoomOperationId],
        state: &GovernanceState,
    ) -> Result<Option<ModerationCover>, ScopedRoomError> {
        let moderation = state.moderation();
        let lane = &row.chain.lane;
        if moderation.onboarding().is_none() {
            return Ok(None);
        }
        let Some(joined_at_ms) = state.joined_at(lane.membership) else {
            return Ok(None);
        };
        // The version in force: by signed time, or a newer one the create's
        // anchor holds, so a create backdated under a re-ask it had seen is
        // judged by that re-ask.
        let (app, room_id) = (self.app, self.room_id);
        let Some(version) = moderation.onboarding_for(row.created_at_ms, |version| {
            governance::anchor_holds(app, room_id, heads, version)
        })?
        else {
            return Ok(None);
        };
        if !moderation.onboarding_pending_under(
            version,
            lane.membership,
            joined_at_ms,
            row.created_at_ms,
        ) || self.held_at(
            lane.at(row.seq),
            heads,
            state,
            RoomPermissions::MANAGE_SPACE,
            false,
        )? {
            return Ok(None);
        }
        Ok(Some(ModerationCover::OnboardingPending))
    }
}

/// What a dry run counts of one channel's content a purge or prune would
/// cover (see `super::super::purge`): the shown, undeleted messages among
/// at most `cap` scanned, the attachments their current revisions name,
/// the oldest one's signed time, and whether the scan stopped at `cap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::scoped_room) struct CoveredCount {
    pub(in crate::scoped_room) messages: u64,
    pub(in crate::scoped_room) attachments: u64,
    pub(in crate::scoped_room) oldest_at_ms: Option<u64>,
    pub(in crate::scoped_room) capped: bool,
}

/// Which creates of a channel a purge or prune covers, by the timeline
/// rows they are listed under (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scoped_room) enum CoveredRows {
    /// `account_id`'s creates of the channel signed at or after `since_ms`:
    /// a purge's.
    Author {
        account_id: AccountId,
        since_ms: u64,
    },
    /// The channel's creates signed before `before_ms`: a prune's.
    Before { before_ms: u64 },
}

impl CoveredRows {
    /// The first and last timeline keys of these rows in `topic`, the
    /// channel's; `None` for none at all.
    fn range(self, topic: RoomScopeId) -> Option<([u8; 72], [u8; 72])> {
        match self {
            Self::Author {
                account_id,
                since_ms,
            } => {
                let author = author_topic(topic, account_id);
                Some((
                    timeline_key(author, since_ms, RoomOperationId::from_bytes(ZERO_ID)),
                    timeline_key(author, u64::MAX, RoomOperationId::from_bytes(MAX_ID)),
                ))
            }
            Self::Before { before_ms: 0 } => None,
            Self::Before { before_ms } => Some((
                timeline_key(topic, 0, RoomOperationId::from_bytes(ZERO_ID)),
                timeline_key(topic, before_ms - 1, RoomOperationId::from_bytes(MAX_ID)),
            )),
        }
    }
}

/// [`CoveredCount`] of `rows` of `channel_id`, leaving out the creates
/// `kept` names, ascending, and those whose author `spared` names (a prune's
/// role order, hostile audit GV-1), scanning at most `cap` rows.
pub(in crate::scoped_room) fn count_covered(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    rows: CoveredRows,
    kept: &[RoomOperationId],
    spared: &dyn Fn(AccountId) -> bool,
    cap: usize,
) -> Result<CoveredCount, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let Some((start, end)) = rows.range(topic) else {
        return Ok(CoveredCount::default());
    };
    let listed = app.store().room_scoped_index_range(
        Table::Timeline,
        &start,
        &end,
        cap.saturating_add(1),
    )?;
    let mut count = CoveredCount {
        capped: listed.len() > cap,
        ..CoveredCount::default()
    };
    let mut batch = IndexBatch::new(app, room_id);
    for (key, _) in listed.iter().take(cap) {
        let (created_at_ms, operation_id) = timeline_position(key)?;
        if kept.binary_search(&operation_id).is_ok() || !batch.shows_undeleted(operation_id)? {
            continue;
        }
        if batch
            .content(operation_id)?
            .is_some_and(|row| spared(row.chain.lane.account_id))
        {
            continue;
        }
        count.messages += 1;
        count.oldest_at_ms = Some(
            count
                .oldest_at_ms
                .map_or(created_at_ms, |oldest| oldest.min(created_at_ms)),
        );
        if let Some(origins) = batch.rows.get(
            Table::MessagePayloadRefs,
            &message_payload_refs_key(operation_id),
        )? {
            count.attachments += u64::try_from(origins.len() / 32).unwrap_or(u64::MAX);
        }
    }
    Ok(count)
}

/// One page of the background deletion of a channel's covered content:
/// the objects of the covered creates read, how many rows were read, and
/// where the next page starts, `None` once the rows end.
pub(in crate::scoped_room) struct CoveredPage {
    /// Each covered object, with what it charged its author's budgets.
    pub(in crate::scoped_room) objects:
        Vec<(ChannelObjectCommitmentDigest, super::flood::ObjectCharge)>,
    /// #51: the covered creates, whose reaction states go with them.
    pub(in crate::scoped_room) creates: Vec<RoomOperationId>,
    pub(in crate::scoped_room) read: usize,
    pub(in crate::scoped_room) next: Option<Vec<u8>>,
}

/// One page of the background deletion of `rows` of `channel_id` (see
/// `super::super::purge`): of at most `limit` listed creates after
/// `cursor`, those a purge or prune covers, with the objects of their own
/// publications and of the edits naming them.
pub(in crate::scoped_room) fn covered_objects_page(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    rows: CoveredRows,
    cursor: Option<&[u8]>,
    limit: usize,
) -> Result<CoveredPage, ScopedRoomError> {
    let topic = channel_topic(room_id, channel_id)?;
    let done = CoveredPage {
        objects: Vec::new(),
        creates: Vec::new(),
        read: 0,
        next: None,
    };
    let Some((start, end)) = rows.range(topic) else {
        return Ok(done);
    };
    let start = cursor.map_or_else(|| start.to_vec(), after);
    if start.as_slice() > end.as_slice() {
        return Ok(done);
    }
    let listed = app
        .store()
        .room_scoped_index_range(Table::Timeline, &start, &end, limit)?;
    let next = if listed.len() == limit {
        listed.last().map(|(key, _)| key.clone())
    } else {
        None
    };
    let mut batch = IndexBatch::new(app, room_id);
    let mut objects = Vec::new();
    let mut creates = Vec::new();
    for (key, _) in &listed {
        let (_, operation_id) = timeline_position(key)?;
        let Some(row) = batch.content(operation_id)? else {
            continue;
        };
        if row.kind != ContentKind::Create || row.standing != ContentStanding::Effective {
            continue;
        }
        if !matches!(
            batch.moderation_cover(operation_id, &row)?,
            Some(ModerationCover::Purged(_) | ModerationCover::Pruned(_))
        ) {
            continue;
        }
        creates.push(operation_id);
        let mut publications = vec![(row.chain.lane_scope, operation_id)];
        {
            let kind = ContentKind::Edit;
            let (touch_start, touch_end) = (
                touches_key(
                    operation_id,
                    kind.code(),
                    0,
                    RoomOperationId::from_bytes(ZERO_ID),
                ),
                touches_key(
                    operation_id,
                    kind.code(),
                    u64::MAX,
                    RoomOperationId::from_bytes(MAX_ID),
                ),
            );
            let touches = batch
                .rows
                .range(Table::Touches, &touch_start, &touch_end, usize::MAX)?;
            for (touch_key, _) in touches {
                let (_, _, touch_id) = touch_of(&touch_key)?;
                if let Some(touch) = batch.content(touch_id)? {
                    publications.push((touch.chain.lane_scope, touch_id));
                }
            }
        }
        for (lane_scope, publication_id) in publications {
            let Some(operation) = batch.operation(lane_scope, publication_id)? else {
                continue;
            };
            let Ok(publication) = decode_scoped_channel_publication(&operation) else {
                continue;
            };
            // Space flood #1: what each object charged its author's budgets.
            objects.push((
                derive_channel_object_commitment_digest(&publication.commitment)?,
                super::flood::ObjectCharge {
                    topic,
                    account: operation.unsigned.id_body.author_account_id,
                    bytes: publication.commitment.binding.ciphertext_bytes,
                },
            ));
        }
    }
    Ok(CoveredPage {
        objects,
        creates,
        read: listed.len(),
        next,
    })
}

impl IndexBatch<'_> {
    /// Whether this batch keeps no object for the stored publication
    /// `operation_id`: a create a moderation rule covers, or an edit of one
    /// (P-MODERATION-SCALE: admission stores no object for content without
    /// effect), and any publication no anchor covers (P-SPACE-AUTHZ section
    /// 1), so a flood written under no anchor costs no more than one over
    /// the rate limit.
    pub(in crate::scoped_room) fn object_moderated(
        &mut self,
        operation_id: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let Some(row) = self.content(operation_id)? else {
            return Ok(false);
        };
        if row.standing == ContentStanding::NoEffect(ScopedRejectReason::Unanchored) {
            return Ok(true);
        }
        let (create_id, create) = match row.kind {
            ContentKind::Create => (operation_id, row),
            ContentKind::Edit => {
                let Some(target) = row.target else {
                    return Ok(false);
                };
                let Some(create) = self.content(target)? else {
                    return Ok(false);
                };
                (target, create)
            }
            _ => return Ok(false),
        };
        if create.kind != ContentKind::Create || create.standing != ContentStanding::Effective {
            return Ok(false);
        }
        // The onboarding gate alone keeps the object: an acceptance that
        // arrives later shows the content.
        Ok(self
            .moderation_cover(create_id, &create)?
            .is_some_and(|cover| cover != ModerationCover::OnboardingPending))
    }
}
