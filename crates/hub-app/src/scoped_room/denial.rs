//! Kick, ban, unban and leave (ADR 0055 plan slice S31b, owner decision 28),
//! and the loss batches every revocation of a permission is authored in
//! (plan slice S34a, owner decision 33): the app half of the Space denials
//! and channel records of plan slices S31a and S34a.
//!
//! [`ScopedRoomUseCases::kick_member`], [`ScopedRoomUseCases::ban_member`]
//! and [`ScopedRoomUseCases::leave_space`] each author one Space-scope
//! denial -- `GRANT_REVOKED` ending the subject's current membership
//! incarnation, `ACCOUNT_BANNED`, or the member's own `MEMBER_LEFT` -- as a
//! loss batch ([`ScopedRoomUseCases::author_loss_batch`]), as the role and
//! Admin revocations of `super::roles` are.
//! [`ScopedRoomUseCases::unban_member`] authors one `OBSERVED_UNBAN` naming
//! every effective ban of its subject this device has admitted. It restores
//! no membership: the account comes back only through a fresh invite,
//! which founds a new incarnation with new grants and new lanes.
//!
//! # Loss batches
//!
//! A loss is a revocation, one subject and what the revocation takes from
//! it: a denial its subject's membership, an unassignment its subject's
//! role, an Admin removal its subject's Admin class, a role deletion the
//! role's bits, a mask reduction the dropped ones from every holder, an
//! ownership transfer its own author's ownership (ADR 0055 plan slice S38,
//! `super::roles`), recorded by that author as a leaver records its leave, and a
//! channel access revocation ([`ScopedRoomUseCases::revoke_channel_access`],
//! ADR 0055 plan slice S34d) that grant's access from its subjects, in its
//! own channel only.
//!
//! A loss states nothing in any channel (ADR 0066, the latest-state loss
//! model): its signed time is the whole boundary. Every device judges a
//! subject's channel position against the latest governance record the
//! position names -- its chain's time -- so what the subject signed before
//! the loss keeps what the loss took and what it signed later loses it,
//! whatever the arrival order ([`hub_room::loss_refuses`]). A loss batch
//! therefore carries the revocations and, for a `manage_channels` holder,
//! the rotation of every channel whose current epoch the loss leaves with a
//! device that lost access -- a denied member, the holder of a role a
//! channel grant names, a removed Admin in a private channel -- but only
//! when the line's current epoch is older than ten minutes. A later loss
//! inside that window records a local owed rotation due a minute later
//! (SEC-1; the row is written in the same commit), and a loss by anyone else
//! waits for a manager's send path or owed rotation, or the sweep (ADR 0055
//! plan slices S32 and S34d; see `super::epoch_rotation` and `super::sweep`),
//! so nothing written there from then on is readable to the subject.
//! Everything commits in one batch. A batch of more than
//! [`MAX_LOSS_BATCH_OPERATIONS`] operations is refused before anything is
//! signed past the revocations, as [`ScopedRoomError::LossBatchTooLarge`]
//! (P-SPACE-AUTHZ decision D5).
//!
//! # Removed devices
//!
//! A device the account removed is no loss in a Space (ADR 0062): every
//! member refuses what it signs at or after its removal by the account's own
//! signed governance (`super::admission`), its past stays as it was, and the
//! rotation away from it is the sweep's (`super::epoch_rotation`'s
//! "Devices").
//!
//! # Refusals
//!
//! Every refusal is decided from local state before anything is signed, as
//! a typed [`ScopedRoomError`]: a device whose own account is no longer a
//! member ([`ScopedRoomError::NotSpaceMember`], through
//! [`authoring::require_space_member`]); a kick or ban aimed at oneself, a
//! denial of the owner, an author without the `kick`, `ban` or `unban` bit,
//! or a kick or ban of a system Admin by anyone but the owner (ADR 0055 plan
//! slice S33b) ([`ScopedRoomError::Rejected`] with the reducer's own
//! reason); a kick of an account that is not a member
//! ([`ScopedRoomError::NotSpaceMember`] naming the subject); a ban of an
//! account already banned ([`ScopedRoomError::AccountBanned`]); and an unban
//! of an account with no effective ban ([`ScopedRoomError::NotBanned`]).

use super::index::PermissionTarget;
use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        KEY_BUNDLE_CHUNK_BYTES, KEY_BUNDLE_CHUNK_DEVICES, KEY_BUNDLE_CHUNK_REF_BYTES,
        KEY_GRANT_DEVICES_PER_ACCOUNT, MASS_MODERATION_MAX_MEMBERS, ROOM_SCOPED_KEYS_SEALED_GROUPS,
        ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES,
    },
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomObservedUnbanAction, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, ScopedRejectReason};

use super::{
    ScopedPurgeWindow, ScopedRoomError, ScopedRoomUseCases, authoring, governance, projection,
};
use crate::StateInvalidationScope;

/// The most operations one loss batch commits (P-SPACE-AUTHZ decision D5):
/// half of what one admission takes, so a role change that needs more --
/// records for hundreds of holders in many channels -- is refused up front
/// rather than failing its commit after holding the room's lock for seconds.
pub(super) const MAX_LOSS_BATCH_OPERATIONS: usize = 5_000;

/// The most HPKE seals one loss batch may author across all its rotations:
/// one full 5,000-member design-point rotation. A second rotation in the same
/// batch would cross it, so a Space-scope loss across many private channels
/// rotates at most the first and leaves the rest to later windows.
pub(super) const MAX_LOSS_BATCH_SEALS: usize = 25_000;

/// The most rotation bytes one loss batch may author: one inline 5,000-member
/// rotation's ~4.7 MB with headroom. The bundle path stores far less lane
/// content; the seal bound is its primary bound.
pub(super) const MAX_LOSS_BATCH_ROTATION_BYTES: usize = 8 * 1024 * 1024;

/// A loss by a `manage_channels` holder rotates in its own batch only when its
/// line's current epoch was announced more than this long before the loss;
/// later losses inside the window wait for a send or the sweep.
pub(super) const IN_BATCH_ROTATION_WINDOW_MS: u64 = 10 * 60 * 1_000;

/// The coalescing window every authoring path reads. Production uses the
/// ten-minute value; the app's tests shorten it so their small millisecond
/// clocks can exercise the boundary without spreading every fixture over ten
/// minutes. The production constant is asserted separately.
#[cfg(not(test))]
const ROTATION_WINDOW_MS: u64 = IN_BATCH_ROTATION_WINDOW_MS;
#[cfg(test)]
pub(super) const TEST_ROTATION_WINDOW_MS: u64 = 100;
#[cfg(test)]
const ROTATION_WINDOW_MS: u64 = TEST_ROTATION_WINDOW_MS;

/// [`ROTATION_WINDOW_MS`] for callers and tests.
pub(super) fn rotation_window_ms() -> u64 {
    ROTATION_WINDOW_MS
}

/// SEC-1: how long after a loss its skipped in-batch rotation stays owed. It
/// keeps a raid clean-up's coalescing and is longer than the sweep's own wait,
/// so the author's watcher still wins while that process lives.
pub(super) const OWED_ROTATION_DELAY_MS: u64 = 60_000;

#[cfg(test)]
thread_local! {
    /// Test-only: a bound this thread's loss batches use in place of
    /// [`MAX_LOSS_BATCH_OPERATIONS`], so a test reaches it with a few records.
    pub(super) static LOSS_BATCH_LIMIT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// The most operations a loss batch commits: [`MAX_LOSS_BATCH_OPERATIONS`],
/// or a test's own bound.
fn loss_batch_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = LOSS_BATCH_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_LOSS_BATCH_OPERATIONS
}

/// [`ScopedRoomError::LossBatchTooLarge`] for `room_id`.
fn loss_batch_too_large(room_id: RoomId) -> ScopedRoomError {
    ScopedRoomError::LossBatchTooLarge {
        room_id,
        limit: loss_batch_limit(),
    }
}

/// The line `revocations`' loss keys: the Space's for a Space-scope loss and
/// the channel's own for a channel-scope one.
fn loss_line(state: &GovernanceState, revocations: &[SignedRoomScopedOperation]) -> RoomChannelId {
    revocations
        .last()
        .and_then(|revocation| revocation.unsigned.id_body.scope.channel_id)
        .and_then(|channel| state.channel_line(channel))
        .unwrap_or_else(|| state.space_line())
}

/// Whether `revocations`' line can rotate in this batch: its current epoch
/// was announced more than [`IN_BATCH_ROTATION_WINDOW_MS`] before `now_ms`.
/// The line is the Space's for a Space-scope loss and the channel's own for a
/// channel-scope one.
fn line_rotation_due(
    state: &GovernanceState,
    revocations: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> bool {
    line_rotation_due_for_window(
        state,
        loss_line(state, revocations),
        now_ms,
        IN_BATCH_ROTATION_WINDOW_MS,
    )
}

/// Whether `line`'s current epoch was announced more than
/// [`IN_BATCH_ROTATION_WINDOW_MS`] before `now_ms`: the loss batch's own
/// window, always the production ten minutes.
pub(super) fn line_rotation_due_for(
    state: &GovernanceState,
    line: RoomChannelId,
    now_ms: u64,
) -> bool {
    line_rotation_due_for_window(state, line, now_ms, rotation_window_ms())
}

fn line_rotation_due_for_window(
    state: &GovernanceState,
    line: RoomChannelId,
    now_ms: u64,
    window_ms: u64,
) -> bool {
    state
        .channel_key_epoch(line)
        .and_then(|current| state.created_at(current.operation_id))
        .is_some_and(|created| now_ms.saturating_sub(created) > window_ms)
}

impl ScopedRoomUseCases {
    /// Kicks `subject_account_id` (`GRANT_REVOKED` of its current membership
    /// incarnation) -- see the module doc. Needs `kick`; the owner
    /// can never be kicked, nor can an account that is not currently a
    /// member. A `manage_channels` holder's kick rotates in its own batch
    /// when the line epoch is older than ten minutes; otherwise the send
    /// path or the sweep rotates it. Returns the kick's own operation id.
    pub fn kick_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id,
            None,
            now_ms,
        )
    }

    /// Bans `subject_account_id` (`ACCOUNT_BANNED`): ends its current
    /// membership incarnation, if it has one, and refuses it every
    /// join -- invite, join link or approved request -- until an unban
    /// observes this ban. Needs `ban`; the account need not be a member, but
    /// the owner can never be banned and an account already banned is refused
    /// ([`ScopedRoomError::AccountBanned`]). With `purge`, the same batch
    /// also purges the account's messages within that window
    /// (P-MODERATION-SCALE, `super::purge`), which needs
    /// `delete_others_messages` as well and is refused before anything is
    /// signed without it. A `manage_channels` holder's ban rotates in its own
    /// batch when the line epoch is older than ten minutes; otherwise the
    /// send path or the sweep rotates it. Returns the ban's own operation id,
    /// the one an unban names.
    pub fn ban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        purge: Option<ScopedPurgeWindow>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            subject_account_id,
            purge,
            now_ms,
        )
    }

    /// Leaves `room_id`'s Space: the local account's own `MEMBER_LEFT`,
    /// ending its current membership incarnation -- see the module doc. Needs no permission bit, only a
    /// membership to leave; the owner cannot leave. A leave is not a ban:
    /// the account can join again through a fresh invite. It rotates no key
    /// itself, which the leaver cannot do: a `manage_channels` holder's
    /// device rotates each channel the leaver could read before it next
    /// writes there (ADR 0055 plan slice S32, `super::epoch_rotation`).
    /// Returns the leave's own operation id.
    pub fn leave_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let left = self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::MEMBER_LEFT,
            account_id,
            None,
            now_ms,
        )?;
        // Webxdc S6r2: the Space's app rooms are no longer pulled once it is left.
        self.app
            .store()
            .webxdc_state()
            .forget_app_rooms_opened(room_id, None)?;
        Ok(left)
    }

    /// Lifts every effective ban of `subject_account_id` this device has
    /// admitted (`OBSERVED_UNBAN`, naming them in ascending id order, in
    /// as many chained unbans as `ROOM_SCOPED_OBSERVED_BANS` needs). Needs
    /// `unban`; refused with [`ScopedRoomError::NotBanned`] when no ban of
    /// the account is in force here. A ban concurrent with this unban, which
    /// it cannot name, stays in force. Restores no membership: the account
    /// joins again only through an invite, join link or approved request
    /// authored after this unban. Returns the last unban's operation id.
    pub fn unban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_bit(
            &state,
            account_id,
            RoomPermissions::UNBAN,
            ScopedRejectReason::UnbanPermissionDenied,
        )?;
        let observed: Vec<RoomOperationId> = state.effective_bans(subject_account_id).collect();
        if observed.is_empty() {
            return Err(ScopedRoomError::NotBanned {
                room_id,
                account_id: subject_account_id,
            });
        }

        // Never-brick SP-4: one unban names at most
        // `ROOM_SCOPED_OBSERVED_BANS` bans, and each lifts only the bans it
        // names, so concurrent bans past that bound are lifted by a chain of
        // unbans committed together.
        let space = authoring::space_scope(room_id);
        let mut unbans = Vec::new();
        for chunk in observed.chunks(hub_core::limits::ROOM_SCOPED_OBSERVED_BANS) {
            let action = RoomObservedUnbanAction {
                version: WireVersion::new(),
                subject_account_id,
                observed_ban_ids: BoundedVec::new(chunk.to_vec())?,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::observed_unban(&action)?;
            let unban = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                &control,
                &unbans,
                now_ms,
            )?;
            unbans.push(unban);
        }
        let operation_id = unbans
            .last()
            .map(|unban| unban.unsigned.operation_id)
            .ok_or(ScopedRoomError::NotBanned {
                room_id,
                account_id: subject_account_id,
            })?;

        // An unban changes who may join this Space. The lanes of an
        // incarnation a ban ended stay cut, but a lane no denial ended is
        // held back only while a ban of its author is in force, so every
        // channel is woken -- as for an unban admitted from elsewhere
        // (`admission`'s own invalidations).
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            });
        }
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations(room_id, unbans, Vec::new(), &authorities, invalidations)?;

        Ok(operation_id)
    }

    /// The shared body of [`Self::kick_member`], [`Self::ban_member`] and
    /// [`Self::leave_space`]: refuses per [`denial_incarnation`], authors the
    /// Space denial and commits it as a loss batch
    /// ([`Self::author_loss_batch`]) with its channel records and, when its
    /// line epoch is old enough, the rotations it leaves due. Returns the
    /// denial's operation id.
    fn author_denial(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        kind: RoomScopedDenialKind,
        subject_account_id: AccountId,
        purge: Option<ScopedPurgeWindow>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::All)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let grant_operation_id =
            denial_incarnation(&state, room_id, kind, account_id, subject_account_id)?;
        if purge.is_some() {
            super::purge::require_purge(&state, account_id, subject_account_id)?;
        }

        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id,
            grant_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::denial(&action)?;
        let denial = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let denial_operation_id = denial.unsigned.operation_id;
        let mut revocations = vec![denial];
        // P-MODERATION-SCALE: a ban's purge rides in its batch, after it.
        if let Some(window) = purge {
            let control = super::purge::purge_control(subject_account_id, window, now_ms)?;
            let purge = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                &control,
                &revocations,
                now_ms,
            )?;
            revocations.push(purge);
        }

        // ADR 0055 plan slice S18: the denial changes this Space's own
        // member list; a leave also takes the Space off the leaver's own
        // Space list.
        let mut invalidations = Vec::new();
        if kind == RoomScopedDenialKind::MEMBER_LEFT {
            invalidations.push(StateInvalidationScope::SpaceList);
        }
        invalidations.push(StateInvalidationScope::Space { room_id });
        if purge.is_some() {
            invalidations.extend(super::purge::content_invalidations(&self.app, room_id)?);
        }
        let manages_channels = super::epoch_rotation::may_rotate(&state, account_id);
        let rotate = kind != RoomScopedDenialKind::MEMBER_LEFT && manages_channels;
        self.author_loss_batch(
            device,
            local_authority,
            revocations,
            rotate,
            invalidations,
            now_ms,
        )?;
        // ADR 0055 plan slice S37c: the leave is recorded in the account's
        // Space directory at once, so the account's other devices hide the
        // Space. Best-effort: the leave has committed, and the session
        // runtime's reconcile records it should this fail.
        if kind == RoomScopedDenialKind::MEMBER_LEFT
            && let Some(incarnation) = grant_operation_id
            && let Err(error) = self.record_space_left(device, room_id, incarnation, now_ms)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped rooms: recording a leave in the Space directory failed"
            );
        }
        if kind == RoomScopedDenialKind::MEMBER_LEFT {
            self.app.scoped_room_runtime.membership_changes().publish();
        }

        Ok(denial_operation_id)
    }

    /// Commits `revocations` -- Space-scope operations `author`'s `device`
    /// signed and checked, each after the one before it, or one channel's
    /// access revocation (ADR 0055 plan slice S34d), and for an ownership
    /// transfer (plan slice S38) the keys sealed ahead of it -- as one loss
    /// batch (see the module doc): with `rotate` and a line epoch older
    /// than [`IN_BATCH_ROTATION_WINDOW_MS`], the rotation of every channel
    /// this device can see whose current epoch they leave with a device that
    /// lost access ([`Self::rotate_exposed_channel`]). A channel access
    /// revocation is a loss in its own channel only, so that channel is the
    /// only one it visits; the last of `revocations` is always a loss. Whether a channel is seen is read from the
    /// governance before the batch ([`governance::state_before_authored`]), so
    /// a leaver visits the channels it held. A deleted channel is
    /// visited not at all, nor is any channel of a deleted Space, so leaving
    /// a deleted Space authors the leave alone (ADR 0055 plan slice S41c):
    /// nothing is written or read there again. `invalidations` are the
    /// revocations' own.
    /// A batch of more than [`MAX_LOSS_BATCH_OPERATIONS`] operations is
    /// refused with [`ScopedRoomError::LossBatchTooLarge`] and commits
    /// nothing (P-SPACE-AUTHZ decision D5). Rotations that would take the
    /// batch past that bound are left to the send path and the sweep.
    pub(super) fn author_loss_batch(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        revocations: Vec<SignedRoomScopedOperation>,
        rotate: bool,
        invalidations: Vec<StateInvalidationScope>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let account_id = author.account_id();
        let before = governance::state_before_authored(&self.app, room_id)?;
        let line = loss_line(&before, &revocations);
        let rotate_requested = rotate;
        // Hostile audit of land/c2: while key management is held back for this
        // author (`GovernanceState::keys_held_back_for`), a loss never fails on
        // its rotation: it commits without one and owes it instead, paid once
        // the hold lifts.
        let rotate = rotate_requested
            && !before.keys_held_back_for(account_id)
            && line_rotation_due(&before, &revocations, now_ms);
        let manages_channels = super::epoch_rotation::may_rotate(&before, account_id);
        let channel_ids = match revocations
            .last()
            .and_then(|r| r.unsigned.id_body.scope.channel_id)
        {
            Some(channel)
                if before
                    .channel_key_epoch(channel)
                    .is_some_and(|e| e.audience.is_some()) =>
            {
                before
                    .channels()
                    .filter_map(|(id, _)| {
                        (id == channel || before.channel_line(id) == Some(before.space_line()))
                            .then_some(id)
                    })
                    .collect()
            }
            Some(channel) => vec![channel],
            None => projection::known_channel_ids(&self.app, room_id)?,
        };
        // ADR 0055 plan slice S41c: a deleted channel, and every channel of a
        // deleted Space, is owed no record and no rotation.
        let seen: Vec<RoomChannelId> = channel_ids
            .into_iter()
            .filter(|channel_id| {
                !before.is_archived()
                    && !before.is_channel_archived(*channel_id)
                    && before.channel_lane_basis(*channel_id, account_id).is_some()
            })
            .collect();
        // Latest state needs no per-channel records: the loss's signed time
        // is the whole boundary. Only encryption rotation remains.
        let mut context = revocations;
        let mut rotated_keys = Vec::new();
        let mut left_exposed = false;
        // The revocations count against the batch bound before any rotation.
        let mut rotation_budget = loss_batch_limit().saturating_sub(context.len());
        let mut seal_budget = MAX_LOSS_BATCH_SEALS;
        let mut byte_budget = MAX_LOSS_BATCH_ROTATION_BYTES;
        for channel_id in seen {
            // Counted before anything is sealed: the announcement, a lane
            // opening, one seal per reader device and the lane or bundle
            // bytes. Operations alone would let 61 private channels of 5,000
            // members fit the 5,000-operation budget while authoring 1.5M
            // seals; the seal and byte budgets stop that.
            let (ops, seals, bytes) = self.rotation_cost_bound(room_id, channel_id)?;
            let rotates_here = rotate
                && !left_exposed
                && ops <= rotation_budget
                && seals <= seal_budget
                && bytes <= byte_budget;
            left_exposed |= rotate && !rotates_here;
            if rotates_here
                && let Some(epoch) = self.rotate_exposed_channel(
                    device, &author, room_id, channel_id, &context, now_ms,
                )?
            {
                rotation_budget = rotation_budget.saturating_sub(epoch.operations.len());
                seal_budget = seal_budget.saturating_sub(seals);
                byte_budget = byte_budget.saturating_sub(bytes);
                context.extend(epoch.operations);
                rotated_keys.push((epoch.epoch_id, epoch.epoch_key));
            }
        }
        if context.len() > loss_batch_limit() {
            return Err(loss_batch_too_large(room_id));
        }
        // SEC-1: a loss leaves the row that makes its rotation owed when this
        // manager asked to rotate but the window or a key-management hold held it back, when the batch
        // bound left any channel exposed, or when it did not ask to rotate at
        // all (a leave, a role or override loss, an ownership acceptance).
        let owed_rotation = (manages_channels && (!rotate || left_exposed))
            .then(|| (line, now_ms.saturating_add(OWED_ROTATION_DELAY_MS)));

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), author);
        match owed_rotation {
            Some((line, due_at_ms)) => self.commit_operations_with_owed_rotation(
                room_id,
                context,
                &authorities,
                invalidations,
                super::OwedRotation { line, due_at_ms },
            )?,
            None => {
                self.commit_operations(room_id, context, Vec::new(), &authorities, invalidations)?
            }
        }
        for (epoch_id, epoch_key) in rotated_keys {
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, epoch_key);
        }
        Ok(())
    }

    /// The most operations rotating `channel_id` now authors: its
    /// announcement, a writer-lane opening and one `KEYS_SEALED` per
    /// [`ROOM_SCOPED_KEYS_SEALED_GROUPS`] reading accounts -- read from the
    /// governance alone, before any key is sealed.
    fn rotation_cost_bound(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(usize, usize, usize), ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(rotation_cost_bound_for(&state, channel_id))
    }
}

/// Moderation pack: which mass action [`ScopedRoomUseCases::mass_deny_members`]
/// takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedMassDenial {
    Kick,
    Ban,
}

/// Why one member of a mass kick or ban was left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedMassSkip {
    /// The local account itself, or the Space's owner.
    NotAllowed,
    /// A system Admin, which only the owner may remove.
    Privileged,
    /// A kick of an account that is no member.
    NotMember,
    /// A ban of an account already banned.
    AlreadyBanned,
}

/// What a mass kick or ban did: the members it removed, in one batch, and
/// the ones it left out, with why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedMassDenialReport {
    pub denied: Vec<AccountId>,
    pub skipped: Vec<(AccountId, ScopedMassSkip)>,
}

impl ScopedRoomUseCases {
    /// Moderation pack: kicks or bans every member of `subjects` -- at most
    /// [`MASS_MODERATION_MAX_MEMBERS`] -- in one loss batch: one denial per
    /// subject, signed in one chain and committed in one transaction, which
    /// syncs as one batch, with at most one rotation per affected channel for
    /// the whole batch ([`Self::author_loss_batch`]), never one per member.
    /// Needs `kick` or `ban`, refused as a whole without it. A subject a
    /// single kick or ban would refuse is left out and reported; the rest go
    /// ahead.
    pub fn mass_deny_members(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        action: ScopedMassDenial,
        subjects: &[AccountId],
        now_ms: u64,
    ) -> Result<ScopedMassDenialReport, ScopedRoomError> {
        if subjects.len() > MASS_MODERATION_MAX_MEMBERS {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: subjects.len(),
                    limit: MASS_MODERATION_MAX_MEMBERS,
                },
            ));
        }
        let (kind, bit, denied_reason) = match action {
            ScopedMassDenial::Kick => (
                RoomScopedDenialKind::GRANT_REVOKED,
                RoomPermissions::KICK,
                ScopedRejectReason::KickPermissionDenied,
            ),
            ScopedMassDenial::Ban => (
                RoomScopedDenialKind::ACCOUNT_BANNED,
                RoomPermissions::BAN,
                ScopedRejectReason::BanPermissionDenied,
            ),
        };
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::All)?;
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_bit(&state, account_id, bit, denied_reason)?;

        let mut report = ScopedMassDenialReport::default();
        let mut revocations: Vec<SignedRoomScopedOperation> = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for subject in subjects.iter().copied() {
            if !seen.insert(subject) {
                continue;
            }
            let grant_operation_id =
                match denial_incarnation(&state, room_id, kind, account_id, subject) {
                    Ok(grant) => grant,
                    Err(error) => {
                        report.skipped.push((subject, mass_skip(&error)));
                        continue;
                    }
                };
            let denial = RoomScopedDenialAction {
                version: WireVersion::new(),
                kind,
                subject_account_id: subject,
                grant_operation_id,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::denial(&denial)?;
            let signed = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                &control,
                &revocations,
                now_ms,
            )?;
            revocations.push(signed);
            report.denied.push(subject);
        }
        if revocations.is_empty() {
            return Ok(report);
        }
        let manages_channels = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        self.author_loss_batch(
            device,
            local_authority,
            revocations,
            manages_channels,
            vec![StateInvalidationScope::Space { room_id }],
            now_ms,
        )?;
        Ok(report)
    }

    /// Moderation pack, the raid shortcut: every current member who joined
    /// at or after `since_ms` by its signed join time, but the local
    /// account, the owner and -- unless the local account owns the Space --
    /// the system Admins: what "ban everyone who joined in the last N
    /// minutes" names, in account order, at most
    /// [`MASS_MODERATION_MAX_MEMBERS`].
    pub fn members_joined_since(
        &self,
        room_id: RoomId,
        since_ms: u64,
    ) -> Result<Vec<AccountId>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        let by_owner = state.owner_account_id() == Some(account_id);
        Ok(state
            .members()
            .filter(|(member, membership)| {
                *member != account_id
                    && state.owner_account_id() != Some(*member)
                    && (by_owner || !state.is_admin(*member))
                    && state
                        .joined_at(*membership)
                        .is_some_and(|joined| joined >= since_ms)
            })
            .map(|(member, _)| member)
            .take(MASS_MODERATION_MAX_MEMBERS)
            .collect())
    }
}

/// Why [`denial_incarnation`]'s refusal left a subject out of a mass action.
fn mass_skip(error: &ScopedRoomError) -> ScopedMassSkip {
    match error {
        ScopedRoomError::NotSpaceMember { .. } => ScopedMassSkip::NotMember,
        ScopedRoomError::AccountBanned { .. } => ScopedMassSkip::AlreadyBanned,
        ScopedRoomError::Rejected(ScopedRejectReason::PrivilegedSubject) => {
            ScopedMassSkip::Privileged
        }
        _ => ScopedMassSkip::NotAllowed,
    }
}

/// The membership incarnation a `kind` denial of `subject_account_id` by
/// `author_account_id` names -- the subject's current one for a kick or a
/// leave, none for a ban -- once every refusal the module doc lists for it
/// is ruled out, in the reducer's own order: who may deny whom, then the
/// author's bit and an Admin subject, then the subject's standing.
fn denial_incarnation(
    state: &GovernanceState,
    room_id: RoomId,
    kind: RoomScopedDenialKind,
    author_account_id: AccountId,
    subject_account_id: AccountId,
) -> Result<Option<RoomOperationId>, ScopedRoomError> {
    let self_authored = author_account_id == subject_account_id;
    if self_authored != (kind == RoomScopedDenialKind::MEMBER_LEFT) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::InvalidDenialContext,
        ));
    }
    if state.owner_account_id() == Some(subject_account_id) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OwnerCannotBeDenied,
        ));
    }
    let current = || {
        state
            .membership(subject_account_id)
            .map(Some)
            .ok_or(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: subject_account_id,
            })
    };
    match kind {
        RoomScopedDenialKind::GRANT_REVOKED => {
            require_bit(
                state,
                author_account_id,
                RoomPermissions::KICK,
                ScopedRejectReason::KickPermissionDenied,
            )?;
            require_unprivileged(state, author_account_id, subject_account_id)?;
            current()
        }
        RoomScopedDenialKind::ACCOUNT_BANNED => {
            require_bit(
                state,
                author_account_id,
                RoomPermissions::BAN,
                ScopedRejectReason::BanPermissionDenied,
            )?;
            require_unprivileged(state, author_account_id, subject_account_id)?;
            if state.is_banned(subject_account_id) {
                return Err(ScopedRoomError::AccountBanned {
                    room_id,
                    account_id: subject_account_id,
                });
            }
            Ok(None)
        }
        // A leave: the leaver's own current incarnation, which
        // `authoring::require_space_member` already established it holds.
        _ => current(),
    }
}

/// Refuses with the reducer's own `denied` reason unless `account_id`
/// currently holds `bit`.
fn require_bit(
    state: &GovernanceState,
    account_id: AccountId,
    bit: RoomPermissions,
    denied: ScopedRejectReason,
) -> Result<(), ScopedRoomError> {
    if state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(bit))
    {
        Ok(())
    } else {
        Err(ScopedRoomError::Rejected(denied))
    }
}

/// Refuses with the reducer's own `PrivilegedSubject` a kick or ban of a
/// system Admin by anyone but the owner (ADR 0055 plan slice S33a, owner
/// decision 30), which the reducer would admit without effect.
fn require_unprivileged(
    state: &GovernanceState,
    author_account_id: AccountId,
    subject_account_id: AccountId,
) -> Result<(), ScopedRoomError> {
    let by_owner = state.owner_account_id() == Some(author_account_id);
    if !by_owner && state.is_admin(subject_account_id) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PrivilegedSubject,
        ));
    }
    Ok(())
}

/// The operations, HPKE seals and lane bytes a rotation of `channel_id` may
/// author, from governance alone. Seals count the design-point maximum of
/// [`KEY_GRANT_DEVICES_PER_ACCOUNT`] devices per current member; bytes are the
/// inline lane groups, or the bundle header and chunks when bundle custody is
/// on.
pub(super) fn rotation_cost_bound_for(
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> (usize, usize, usize) {
    let readers = state
        .members()
        .filter(|(account_id, _)| state.channel_lane_basis(channel_id, *account_id).is_some())
        .count();
    let groups = readers.div_ceil(ROOM_SCOPED_KEYS_SEALED_GROUPS);
    let ops = 2 + usize::from(state.channel_audience(channel_id).is_some()) + groups;
    let seals = readers.saturating_mul(KEY_GRANT_DEVICES_PER_ACCOUNT);
    let bundle =
        super::key_bundle::BUNDLE_ROTATIONS_ENABLED && readers > ROOM_SCOPED_KEYS_SEALED_GROUPS;
    let bytes = if bundle {
        let chunks = seals.div_ceil(KEY_BUNDLE_CHUNK_DEVICES);
        1 + 6 * 32
            + 5
            + 3
            + 2
            + chunks * KEY_BUNDLE_CHUNK_REF_BYTES
            + chunks * KEY_BUNDLE_CHUNK_BYTES
    } else {
        groups * ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES
    };
    (ops, seals, bytes)
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn the_production_coalescing_window_is_ten_minutes() {
        assert_eq!(IN_BATCH_ROTATION_WINDOW_MS, 600_000);
    }
}
