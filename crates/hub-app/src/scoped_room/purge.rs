//! A member's purge and a channel's prune (P-MODERATION-SCALE sections 1 to
//! 3): one governance record each, never one per message.
//!
//! # Purge
//!
//! [`ScopedRoomUseCases::purge_member_messages`] signs one Space-scope
//! `MEMBER_PURGED`: every message of its subject, in every channel, signed
//! within the window and written before the purge, has no effect. It needs
//! `delete_others_messages` and follows a ban's role order: never the owner,
//! an Admin only by the owner. A ban can carry one in its own batch
//! ([`ScopedRoomUseCases::ban_member`]).
//!
//! # Prune
//!
//! [`ScopedRoomUseCases::prune_content`] signs one `CONTENT_PRUNED` in each
//! channel's own scope -- so no Space record names a private channel, and a
//! whole-Space prune writes one record per channel, never one per message:
//! every message there signed before the cutoff has no effect, but the
//! pinned ones it keeps by default. It needs `manage_channels` and
//! `delete_others_messages` in each channel, as deleting the channel needs
//! `manage_channels`.
//!
//! A prune by anyone but the owner leaves the owner's and the Admins' content
//! (an Admin's leaves the other Admins'), the role order a purge follows
//! (hostile audit GV-1, `hub_room::ModerationPrune::spared`).
//!
//! # What deletion means
//!
//! The signed lane operations stay as chain evidence; their content goes.
//! Every reader hides covered content at once (`index`'s moderation
//! module), admission keeps no object of it, and gossip does not push it.
//! What this device held before is deleted behind a cursor, a page of at
//! most [`DELETION_PAGE`] creates at a time
//! ([`continue_moderation_deletion`]): each admission or authored commit in
//! the room takes the next page, and a restart resumes where the cursor
//! stands. A modified client can keep copies; deletion binds honest
//! clients only.
//!
//! # Grace and void
//!
//! The owner may void a purge or a prune (ADR 0066 section 7, hostile audit
//! GV-1); its content then shows again. So a device deletes nothing of a
//! purge or prune before [`DELETION_GRACE_MS`] after it first saw it here --
//! its own clock from that first sight, never the record's signed time, which
//! its author chose. A void within the grace restores the content from what
//! this device still holds, with no refetch; after it the deletion is final.
//!
//! # Dry runs
//!
//! [`ScopedRoomUseCases::purge_preview`] and
//! [`ScopedRoomUseCases::prune_preview`] count what this device holds: "at
//! least N messages".

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::ROOM_CONTENT_PRUNE_KEPT,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomContentPrunedAction, RoomMemberPurgedAction, RoomScopedControlAction,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::{RoomScopedIndexDelta, RoomScopedIndexTable, Store};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, carries_messages, channel_settings, governance,
    index, projection,
};
use crate::{HubApp, StateInvalidationScope};

const HOUR_MS: u64 = 3_600_000;

/// Covered creates one deletion pass reads at most (see the module doc).
pub const DELETION_PAGE: usize = 1_024;

/// Creates a dry run reads at most per channel.
const PREVIEW_SCAN: usize = 10_000;

#[cfg(test)]
thread_local! {
    /// Test-only: a page this thread's deletion passes read in place of
    /// [`DELETION_PAGE`], so a test reaches several pages with a few
    /// messages.
    pub(super) static DELETION_PAGE_LIMIT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// The creates one deletion pass reads: [`DELETION_PAGE`], or a test's own
/// bound.
fn deletion_page() -> usize {
    #[cfg(test)]
    if let Some(limit) = DELETION_PAGE_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    DELETION_PAGE
}

/// The index-meta tag of a deletion cursor row: `room ++ tag ++ record ++
/// channel` to the timeline key the next page starts after, empty once done,
/// and `room ++ tag` to the fingerprint of the jobs all done.
const DELETION_CURSOR_TAG: u8 = 0x77;

/// How long a device keeps the content of a purge or prune after it first saw
/// the record, so an owner's void restores it from what is held (see the
/// module doc's "Grace and void").
pub const DELETION_GRACE_MS: u64 = 24 * HOUR_MS;

/// The index-meta tag of a grace row: `room ++ tag ++ record ++ channel` to
/// the big-endian millisecond this device first saw that job.
const DELETION_GRACE_TAG: u8 = 0x7c;

#[cfg(test)]
thread_local! {
    /// Test-only: this thread's grace in place of [`DELETION_GRACE_MS`], 0 until
    /// a grace test sets it, so the deletion tests see their pages at once.
    pub(super) static DELETION_GRACE_LIMIT: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// The grace a deletion waits: [`DELETION_GRACE_MS`].
#[cfg(not(test))]
fn deletion_grace_ms() -> u64 {
    DELETION_GRACE_MS
}

/// The grace a deletion waits: this test thread's own.
#[cfg(test)]
fn deletion_grace_ms() -> u64 {
    DELETION_GRACE_LIMIT.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Test-only: the job cursor rows this thread's deletion passes read.
    pub(super) static JOB_CURSOR_READS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// The cursor row of one deletion job, `None` before its first page.
fn job_cursor(store: &Store, key: &[u8]) -> Result<Option<Vec<u8>>, ScopedRoomError> {
    #[cfg(test)]
    JOB_CURSOR_READS.with(|reads| reads.set(reads.get() + 1));
    Ok(store.room_scoped_index_get(RoomScopedIndexTable::IndexMeta, key)?)
}

fn deletion_grace_key(
    room_id: RoomId,
    record: RoomOperationId,
    channel_id: RoomChannelId,
) -> Vec<u8> {
    let mut key = room_id.as_bytes().to_vec();
    key.push(DELETION_GRACE_TAG);
    key.extend(record.as_bytes());
    key.extend(channel_id.as_bytes());
    key
}

/// Whether the grace of the job `(record, channel_id)` is over at `now_ms`: its first sight is
/// written here when there is none yet. Without a clock nothing is deleted.
fn deletion_grace_over(
    store: &Store,
    delta: &mut RoomScopedIndexDelta,
    key: &[u8],
    now_ms: Option<u64>,
) -> Result<bool, ScopedRoomError> {
    let grace = deletion_grace_ms();
    if grace == 0 {
        return Ok(true);
    }
    let Some(now_ms) = now_ms else {
        return Ok(false);
    };
    let first_seen = store
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, key)?
        .and_then(|value| <[u8; 8]>::try_from(value.as_slice()).ok())
        .map(u64::from_be_bytes);
    match first_seen {
        Some(first_seen) => Ok(now_ms.saturating_sub(first_seen) >= grace),
        None => {
            delta.put(RoomScopedIndexTable::IndexMeta, key, &now_ms.to_be_bytes());
            Ok(false)
        }
    }
}

/// Drops the grace rows of `room_id` whose job is gone -- a voided purge or prune, or one whose
/// deletion finished -- so what this device keeps follows the live jobs.
fn forget_stale_graces(
    store: &Store,
    delta: &mut RoomScopedIndexDelta,
    room_id: RoomId,
    live: &std::collections::BTreeSet<Vec<u8>>,
) -> Result<(), ScopedRoomError> {
    let mut prefix = room_id.as_bytes().to_vec();
    prefix.push(DELETION_GRACE_TAG);
    let mut end = prefix.clone();
    end.extend([u8::MAX; 64]);
    for (key, _) in
        store.room_scoped_index_range(RoomScopedIndexTable::IndexMeta, &prefix, &end, usize::MAX)?
    {
        if !live.contains(&key) {
            delta.delete(RoomScopedIndexTable::IndexMeta, &key);
        }
    }
    Ok(())
}

/// How far back a purge reaches from its own signed time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedPurgeWindow {
    LastHour,
    LastDay,
    LastWeek,
    All,
}

impl ScopedPurgeWindow {
    /// The purge's `since_ms` for one signed at `now_ms`: 0 for all.
    #[must_use]
    pub const fn since_ms(self, now_ms: u64) -> u64 {
        match self {
            Self::LastHour => now_ms.saturating_sub(HOUR_MS),
            Self::LastDay => now_ms.saturating_sub(24 * HOUR_MS),
            Self::LastWeek => now_ms.saturating_sub(7 * 24 * HOUR_MS),
            Self::All => 0,
        }
    }
}

/// What a purge would delete here: at least `messages` shown messages of
/// its subject, `capped` when a channel held more than a dry run reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedPurgePreview {
    pub messages: u64,
    pub capped: bool,
}

/// What a prune would delete here: at least `messages` shown messages and
/// the `attachments` their current revisions name, the oldest signed at
/// `oldest_at_ms`; `capped` when a channel held more than a dry run reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedPrunePreview {
    pub messages: u64,
    pub attachments: u64,
    pub oldest_at_ms: Option<u64>,
    pub capped: bool,
}

impl ScopedRoomUseCases {
    /// Purges `subject_account_id`'s messages signed within `window` of
    /// `now_ms` in every channel (`MEMBER_PURGED`, see the module doc).
    /// Refused before anything is signed, as a typed [`ScopedRoomError`]: a
    /// device whose account is no member, a deleted Space, an account
    /// without `delete_others_messages` (`PurgePermissionDenied`), the
    /// owner as subject (`OwnerCannotBePurged`) and an Admin purged by
    /// anyone but the owner (`PrivilegedSubject`). Returns the purge's own
    /// operation id.
    pub fn purge_member_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        window: ScopedPurgeWindow,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_space(&state)?;
        require_purge(&state, account_id, subject_account_id)?;

        let control = purge_control(subject_account_id, window, now_ms)?;
        let purge = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room_id),
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let purge_operation_id = purge.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // T4: the room joins the durable deletion set before the purge commits, so a quiet Space
        // is still visited and finished at the next start.
        if let Err(error) = self.app.store().mark_room_scoped_deletion_open(room_id) {
            tracing::warn!(room = ?room_id, ?error, "scoped purge: the deletion room was not recorded");
        }
        self.commit_one(
            room_id,
            purge,
            Vec::new(),
            &authorities,
            content_invalidations(&self.app, room_id)?,
        )?;
        Ok(purge_operation_id)
    }

    /// What [`Self::purge_member_messages`] would delete here now (see the
    /// module doc's "Dry runs"), in every message channel the local account
    /// reads (a text channel or an app room, plan slice S1).
    pub fn purge_preview(
        &self,
        room_id: RoomId,
        subject_account_id: AccountId,
        window: ScopedPurgeWindow,
        now_ms: u64,
    ) -> Result<ScopedPurgePreview, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        index::ensure_index_ready(&self.app, room_id)?;
        let rows = index::CoveredRows::Author {
            account_id: subject_account_id,
            since_ms: window.since_ms(now_ms),
        };
        let mut preview = ScopedPurgePreview::default();
        for channel_id in readable_message_channels(&state, account_id) {
            let count = index::count_covered(
                &self.app,
                room_id,
                channel_id,
                rows,
                &[],
                &|_| false,
                PREVIEW_SCAN,
            )?;
            preview.messages += count.messages;
            preview.capped |= count.capped;
        }
        Ok(preview)
    }

    /// Prunes the content signed before `before_ms` of `channel_ids`, or of
    /// every message channel the local account reads when `None`, keeping their
    /// pinned messages when `keep_pinned` (`CONTENT_PRUNED`, one per
    /// channel in its own scope, all in one batch; see the module doc).
    /// Refused before anything is signed, as a typed [`ScopedRoomError`]: a
    /// device whose account is no member, a deleted Space or channel, a
    /// channel it does not read, and an account without `manage_channels`
    /// and `delete_others_messages` (`PrunePermissionDenied`). Returns the
    /// prunes' operation ids, none for no channel.
    pub fn prune_content(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_ids: Option<&[RoomChannelId]>,
        before_ms: u64,
        keep_pinned: bool,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_space(&state)?;
        let needed =
            RoomPermissions::MANAGE_CHANNELS.union(RoomPermissions::DELETE_OTHERS_MESSAGES);
        if !state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(needed))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PrunePermissionDenied,
            ));
        }
        let targets = match channel_ids {
            Some(channel_ids) => {
                for channel_id in channel_ids {
                    channel_settings::require_live_channel(&state, *channel_id)?;
                    if state.channel_access(account_id, *channel_id).is_none() {
                        return Err(ScopedRoomError::NoChannelAccess {
                            room_id,
                            channel_id: *channel_id,
                            account_id,
                        });
                    }
                }
                channel_ids.to_vec()
            }
            None => readable_message_channels(&state, account_id),
        };
        // Space red team (data loss #2): every member refuses a cutoff past the prune's own
        // signed time and the allowed skew; refuse it before anything is signed.
        if !hub_room::prune_cutoff_allowed(before_ms, now_ms) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PruneCutoffAfterSigning,
            ));
        }
        let mut signed = Vec::with_capacity(targets.len());
        for channel_id in &targets {
            let kept = if keep_pinned {
                self.kept_pins(&state, *channel_id, before_ms)?
            } else {
                Vec::new()
            };
            let action = RoomContentPrunedAction {
                version: WireVersion::new(),
                before_ms,
                kept: BoundedVec::new(kept)?,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::content_pruned(&action)?;
            let prune = governance::sign(
                &self.app,
                device,
                authoring::channel_scope(room_id, *channel_id),
                &local_authority,
                &control,
                &signed,
                now_ms,
            )?;
            signed.push(prune);
        }
        let operation_ids = signed
            .iter()
            .map(|prune| prune.unsigned.operation_id)
            .collect();
        if signed.is_empty() {
            return Ok(operation_ids);
        }
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        invalidations.extend(targets.iter().map(|channel_id| {
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: *channel_id,
            }
        }));
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        if let Err(error) = self.app.store().mark_room_scoped_deletion_open(room_id) {
            tracing::warn!(room = ?room_id, ?error, "scoped prune: the deletion room was not recorded");
        }
        self.commit_operations(room_id, signed, Vec::new(), &authorities, invalidations)?;
        Ok(operation_ids)
    }

    /// What [`Self::prune_content`] would delete here now (see the module
    /// doc's "Dry runs").
    pub fn prune_preview(
        &self,
        room_id: RoomId,
        channel_ids: Option<&[RoomChannelId]>,
        before_ms: u64,
        keep_pinned: bool,
    ) -> Result<ScopedPrunePreview, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        index::ensure_index_ready(&self.app, room_id)?;
        let targets = match channel_ids {
            Some(channel_ids) => channel_ids
                .iter()
                .copied()
                .filter(|channel_id| state.channel_access(account_id, *channel_id).is_some())
                .collect(),
            None => readable_message_channels(&state, account_id),
        };
        // Hostile audit GV-1: a prune by anyone but the owner leaves the owner's and the
        // Admins' content, its author's own excepted (`hub_room::ModerationPrune::spared`).
        let owner = state.owner_account_id();
        let spared = |author: AccountId| {
            owner != Some(account_id)
                && author != account_id
                && (owner == Some(author) || state.is_admin(author))
        };
        let mut preview = ScopedPrunePreview::default();
        for channel_id in targets {
            let kept = if keep_pinned {
                self.kept_pins(&state, channel_id, before_ms)?
            } else {
                Vec::new()
            };
            let count = index::count_covered(
                &self.app,
                room_id,
                channel_id,
                index::CoveredRows::Before { before_ms },
                &kept,
                &spared,
                PREVIEW_SCAN,
            )?;
            preview.messages += count.messages;
            preview.attachments += count.attachments;
            preview.capped |= count.capped;
            preview.oldest_at_ms = match (preview.oldest_at_ms, count.oldest_at_ms) {
                (Some(oldest), Some(other)) => Some(oldest.min(other)),
                (oldest, other) => oldest.or(other),
            };
        }
        Ok(preview)
    }

    /// The pinned creates of `channel_id` signed before `before_ms` a prune
    /// keeps, ascending. Refuses the prune if the wire bound cannot keep every pin.
    fn kept_pins(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        before_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let mut kept = Vec::new();
        for (_, message) in state.live_pins(channel_id) {
            // Unknown creation times must be protected too: content may arrive later.
            if index::content_created_at(&self.app, state.room_id(), message)?
                .is_none_or(|created_at_ms| created_at_ms < before_ms)
            {
                kept.push(message);
            }
        }
        kept.sort_unstable();
        kept.dedup();
        if kept.len() > ROOM_CONTENT_PRUNE_KEPT {
            return Err(ScopedRoomError::PrunePinsExceeded {
                channel_id,
                max: ROOM_CONTENT_PRUNE_KEPT,
                actual: kept.len(),
            });
        }
        Ok(kept)
    }
}

/// Refuses a purge of `subject_account_id` by `author_account_id` the
/// room's governance would leave without effect (see the module doc), with
/// its own reason.
pub(super) fn require_purge(
    state: &GovernanceState,
    author_account_id: AccountId,
    subject_account_id: AccountId,
) -> Result<(), ScopedRoomError> {
    if !state
        .permission_of(author_account_id)
        .is_some_and(|held| held.contains(RoomPermissions::DELETE_OTHERS_MESSAGES))
    {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PurgePermissionDenied,
        ));
    }
    let owner = state.owner_account_id();
    if owner == Some(subject_account_id) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OwnerCannotBePurged,
        ));
    }
    if owner != Some(author_account_id) && state.is_admin(subject_account_id) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PrivilegedSubject,
        ));
    }
    Ok(())
}

/// The `MEMBER_PURGED` control of `subject_account_id`'s messages within
/// `window` of `now_ms`.
pub(super) fn purge_control(
    subject_account_id: AccountId,
    window: ScopedPurgeWindow,
    now_ms: u64,
) -> Result<RoomScopedControlAction, ScopedRoomError> {
    let action = RoomMemberPurgedAction {
        version: WireVersion::new(),
        subject_account_id,
        since_ms: window.since_ms(now_ms),
        ext: Default::default(),
    };
    Ok(RoomScopedControlAction::member_purged(&action)?)
}

/// What a purge changes for its readers: the Space and every channel this
/// device knows.
pub(super) fn content_invalidations(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Vec<StateInvalidationScope>, ScopedRoomError> {
    let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
    invalidations.extend(
        projection::known_channel_ids(app, room_id)?
            .into_iter()
            .map(|channel_id| StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }),
    );
    Ok(invalidations)
}

/// The live message channels (text, or an app room since plan slice S1)
/// `account_id` reads in `state`.
fn readable_message_channels(state: &GovernanceState, account_id: AccountId) -> Vec<RoomChannelId> {
    state
        .channels()
        .filter(|(channel_id, channel)| {
            carries_messages(channel.channel_type)
                && channel.archived.is_none()
                && state.channel_access(account_id, *channel_id).is_some()
        })
        .map(|(channel_id, _)| channel_id)
        .collect()
}

/// The deletion cursor row of `job`'s deletion -- a record's in one channel
/// -- or, for `None`, the row holding the fingerprint of the jobs done.
fn deletion_cursor_key(room_id: RoomId, job: Option<(RoomOperationId, RoomChannelId)>) -> Vec<u8> {
    let mut key = room_id.as_bytes().to_vec();
    key.push(DELETION_CURSOR_TAG);
    if let Some((record, channel_id)) = job {
        key.extend(record.as_bytes());
        key.extend(channel_id.as_bytes());
    }
    key
}

/// T4: whether a just-admitted or just-authored batch contains a purge or a prune, so the room's
/// durable deletion set gets it even when a peer's ban carried the purge.
/// S6: whether this admission batch carries a purge or prune, whose room joins the durable
/// deletion set in the same commit.
pub(super) fn batch_has_deletion_work(
    operations: &[hub_room::VerifiedRoomScopedOperation],
) -> bool {
    use hub_core::room_scoped_control::DecodedRoomScopedControlAction;
    operations.iter().any(|operation| {
        matches!(
            hub_core::room_scoped_control::decode_room_scoped_control_action(operation.operation()),
            Ok(DecodedRoomScopedControlAction::MemberPurged(_)
                | DecodedRoomScopedControlAction::ContentPruned(_))
        )
    })
}

/// The next page of the background deletion of `room_id`'s purged and
/// pruned content (see the module doc), run after each admission and
/// authored commit under the room lock, and at start and on a timer
/// (`super::maintenance`, L4) so a quiet room finishes too. Best effort: a
/// failure is logged and the next commit or pass tries again.
pub(super) fn continue_moderation_deletion(app: &HubApp, room_id: RoomId) {
    if let Err(error) = moderation_deletion_page(app, room_id) {
        tracing::warn!(
            room = ?room_id,
            ?error,
            "scoped moderation: deleting purged or pruned content failed"
        );
    }
}

/// Clears `room_id`'s open-deletion marker only when it has one: a room with
/// no purge or prune has none, and an empty durable commit after every
/// admission would put every relayed record before it on disk.
fn clear_moderation_deletion_if_open(
    store: &Store,
    room_id: RoomId,
) -> Result<(), ScopedRoomError> {
    if store.room_scoped_deletion_open(room_id)? {
        store.clear_room_scoped_deletion_open(room_id)?;
    }
    Ok(())
}

/// [`continue_moderation_deletion`]: of every (record, channel) job still
/// open, reads at most [`DELETION_PAGE`] creates in all, deletes the objects
/// of those covered, and moves each job's cursor on. Once every job is done
/// a fingerprint of them is kept, so a Space whose deletions are complete,
/// or that has no purge or prune, costs one read of its governance and at
/// most one row: the grace rows are kept up only while a job is open, and
/// all go when the last one finishes or is voided.
fn moderation_deletion_page(app: &HubApp, room_id: RoomId) -> Result<(), ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    let store = app.store();
    if let Ok(local) = app.scoped_room_runtime.local_account_id(store)
        && state.has_joined(local)
        && !state.is_member(local)
    {
        // T4: a Space this account left is never visited again.
        clear_moderation_deletion_if_open(store, room_id)?;
        return Ok(());
    }
    let moderation = state.moderation();
    let mut jobs = Vec::new();
    for (channel_id, channel) in state.channels() {
        if !carries_messages(channel.channel_type) {
            continue;
        }
        for prune in moderation.prunes_of(channel_id) {
            jobs.push((
                prune.operation_id,
                channel_id,
                index::CoveredRows::Before {
                    before_ms: prune.cutoff_ms(),
                },
            ));
        }
        for (account_id, purges) in moderation.purges() {
            for purge in purges {
                jobs.push((
                    purge.operation_id,
                    channel_id,
                    index::CoveredRows::Author {
                        account_id,
                        since_ms: purge.since_ms,
                    },
                ));
            }
        }
    }
    if jobs.is_empty() {
        // Hostile audit GV-1: every job was voided, and with them their grace rows go. The
        // room is in the deletion set while a job it learned of is open.
        if store.room_scoped_deletion_open(room_id)? {
            let mut graces = RoomScopedIndexDelta::for_room(room_id);
            forget_stale_graces(store, &mut graces, room_id, &Default::default())?;
            if !graces.is_empty() {
                store.commit_room_scoped_index(&graces)?;
            }
            store.clear_room_scoped_deletion_open(room_id)?;
        }
        return Ok(());
    }
    let mut fingerprint = blake3::Hasher::new();
    for (record, channel_id, _) in &jobs {
        fingerprint.update(record.as_bytes());
        fingerprint.update(channel_id.as_bytes());
    }
    let fingerprint = fingerprint.finalize().as_bytes().to_vec();
    let done_key = deletion_cursor_key(room_id, None);
    if store
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &done_key)?
        .as_ref()
        == Some(&fingerprint)
    {
        clear_moderation_deletion_if_open(store, room_id)?;
        return Ok(());
    }
    // Hostile audit GV-1: the grace rows of open jobs stay; a voided or finished job's go.
    let mut live_graces = std::collections::BTreeSet::new();
    for (record, channel_id, _) in &jobs {
        let key = deletion_cursor_key(room_id, Some((*record, *channel_id)));
        if !job_cursor(store, &key)?.as_ref().is_some_and(Vec::is_empty) {
            live_graces.insert(deletion_grace_key(room_id, *record, *channel_id));
        }
    }
    let mut graces = RoomScopedIndexDelta::for_room(room_id);
    forget_stale_graces(store, &mut graces, room_id, &live_graces)?;
    if !graces.is_empty() {
        store.commit_room_scoped_index(&graces)?;
    }
    let mut budget = deletion_page();
    let now_ms = super::session_runtime::current_time_ms();
    let mut open = false;
    let mut objects = Vec::new();
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    // #51: the covered messages' reaction states, and a purged member's own.
    let mut reactions = index::IndexBatch::new(app, room_id);
    for (record, channel_id, rows) in jobs {
        let key = deletion_cursor_key(room_id, Some((record, channel_id)));
        let cursor = job_cursor(store, &key)?;
        if cursor.as_ref().is_some_and(Vec::is_empty) {
            continue;
        }
        // Hostile audit GV-1: nothing goes before the grace from this device's first sight.
        if cursor.is_none()
            && !deletion_grace_over(
                store,
                &mut delta,
                &deletion_grace_key(room_id, record, channel_id),
                now_ms,
            )?
        {
            open = true;
            continue;
        }
        if budget == 0 {
            open = true;
            break;
        }
        let topic = index::channel_topic(room_id, channel_id)?;
        // A windowed purge covers only creates at or after `since_ms`; the covered targets'
        // own reaction and vote rows go with them below. Only an all-time purge removes every
        // state the subject holds in the channel.
        if cursor.is_none()
            && let index::CoveredRows::Author {
                account_id,
                since_ms: 0,
            } = rows
        {
            super::reaction_states::forget_reactor(reactions.rows(), topic, account_id)?;
            super::poll_states::forget_voter(reactions.rows(), room_id, topic, account_id)?;
        }
        let page =
            index::covered_objects_page(app, room_id, channel_id, rows, cursor.as_deref(), budget)?;
        for create in &page.creates {
            super::reaction_states::forget_target(reactions.rows(), topic, *create, true)?;
            super::poll_states::forget_target(reactions.rows(), room_id, topic, *create)?;
            index::edit_times(reactions.rows(), room_id, channel_id, *create, false)?;
        }
        budget = budget.saturating_sub(page.read);
        // Space flood #1: each object goes through a reclaim row, in the
        // commit below, crediting its author's budgets when it was held.
        for (digest, charge) in page.objects {
            if store.room_scoped_object_exists(digest)? {
                reactions.credit_object(charge)?;
            }
            objects.push(digest);
        }
        open |= page.next.is_some();
        delta.put(
            RoomScopedIndexTable::IndexMeta,
            &key,
            &page.next.unwrap_or_default(),
        );
    }
    if !open {
        delta.put(RoomScopedIndexTable::IndexMeta, &done_key, &fingerprint);
        // Every job is done: no grace row is needed any more.
        forget_stale_graces(store, &mut delta, room_id, &Default::default())?;
    }
    for digest in objects {
        reactions.rows().put(
            RoomScopedIndexTable::ObjectReclaims,
            &hub_store::object_reclaims_key(digest),
            vec![index::flood::Reclaim::Moderated as u8],
        );
    }
    store.commit_room_scoped_index(&reactions.into_delta()?)?;
    store.commit_room_scoped_index(&delta)?;
    if !open {
        // T4: every job is done; the maintenance pass no longer visits this room.
        clear_moderation_deletion_if_open(store, room_id)?;
    }
    Ok(())
}
