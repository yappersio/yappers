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
//! own channel only. A channel's operation cannot show whether a Space revocation had seen it,
//! so every loss reaches a channel through a record there
//! (`REVOCATION_CUTOFF`) stating the subject's chains in that channel as its
//! author had admitted them; until that record arrives, every device keeps
//! whatever the subject did there with what the loss took pending rather
//! than accepting it. [`ScopedRoomUseCases::author_loss_batch`] therefore
//! authors, in one atomic batch, the revocations and a record of each of
//! their losses in every channel this device can see -- one its account
//! holds access to -- where the subject holds a chain: a writer lane of an
//! incarnation the loss takes from (ADR 0055 plan slice S34b), or its chain
//! in the channel's own authority scope
//! ([`hub_room::GovernanceState::unrecorded_losses_among`]). A lane no
//! grant names -- one written through the Admin class, a role grant or a
//! grant to everyone -- shows only in the content index, so a channel's
//! losses are decided from its governance and the lanes the index lists
//! there ([`ScopedRoomUseCases::fetch_loss_state`], ADR 0055 plan slice
//! S46f), never from a fold of the lanes' content. The reducer admits a
//! record by the revocation's own author without `manage_channels` (ADR
//! 0055 plan slice S33b), so a moderator whose roles give it `kick`, `ban`
//! or `manage_roles` records exactly as the owner does, and a leaver states
//! its own chains. Each record takes this device's next step in its
//! channel's scope, naming that scope's heads alone -- a channel's operation
//! never names one of the Space's -- and is checked by the room's governance
//! as it is signed, after the revocations and the records before it
//! ([`governance::sign`]). Every loss carries its records; a loss batch by a
//! `manage_channels` holder also rotates every channel whose current epoch
//! the loss leaves with a device that lost access -- a denied member, the
//! holder of a role a channel grant names, a removed Admin in a private
//! channel -- each rotation chained after that channel's records, but only
//! when the line's current epoch is older than ten minutes. A later loss
//! inside that window records a local owed rotation due a minute later
//! (SEC-1; the row is written in the same commit), and a loss by anyone else
//! waits for a manager's send path or owed rotation, or the sweep (ADR 0055
//! plan slices S32 and S34d; see `super::epoch_rotation` and `super::sweep`),
//! so nothing written there from then on is readable to the subject. Everything commits in one batch,
//! so this device never holds a
//! revocation without the records and rotations it wrote for it.
//!
//! A role loss that takes only bits no channel judges -- kick, ban, unban,
//! invite, role and Space management, voice -- from a role no access grant
//! names reaches no channel (P-SPACE-AUTHZ slice AZ1), so its batch carries
//! no record. A batch of more than [`MAX_LOSS_BATCH_OPERATIONS`] operations
//! is refused before anything is signed past the revocations, as
//! [`ScopedRoomError::LossBatchTooLarge`] (P-SPACE-AUTHZ decision D5).
//!
//! # Channels the author cannot see
//!
//! A device sees a channel only while its account holds access to it, so a
//! loss's author can miss a channel where the subject holds a chain, and
//! what the subject did there would wait for a record for good. The device
//! of a `manage_channels` holder with access to the channel completes such a
//! loss (ADR 0055 plan slices S33b and S34a): before it next encrypts
//! anything there, in the send path right before the rotation hook
//! (`super::epoch_rotation`), it authors from its own store the record of
//! every loss with effect the channel waits on and has none of yet
//! ([`hub_room::GovernanceState::unrecorded_losses_among`]), all in one batch
//! ([`ScopedRoomUseCases::complete_loss_records`]). Every such device also
//! sweeps the channels a loss it admitted from elsewhere touches (ADR 0055
//! plan slice S34d, `super::sweep`), recording there only the losses whose
//! author does not read the channel, so a record never waits for a send.
//!
//! # Cutoffs
//!
//! A revocation states what its author had admitted, chain by chain. The
//! subject's chains in the revocation's own scope -- the Space's for a
//! denial or a device loss, the channel's authority scope for a record --
//! are cut where the record's own causal past holds them, which every
//! device derives from its frontier, so it lists none of them and no account
//! has too many chains to be cut (P-SPACE-AUTHZ slice AZ0, R-SPACE-7). A
//! channel's record lists the subject's writer lanes there of every
//! membership incarnation the loss takes from
//! ([`hub_room::GovernanceState::loss_incarnations`]; ADR 0055 plan slice
//! S34b, owner decision 31): each lane chain's cutoff is the highest
//! `author_seq` this device admitted, with the operation there as its tip
//! (ADR 0055 plan slice S46b). An earlier incarnation's lanes stay under the
//! denial that ended them. A lane chain nothing admitted here is not listed,
//! which cuts it at 0: whatever the subject did there that this device had
//! not seen loses what the loss took, and a message stays shown iff it is at
//! or below its lane's cutoff. Past
//! [`hub_core::limits::ROOM_SCOPED_CHAIN_CUTOFFS`] lane chains a record keeps
//! those with the highest tips and cuts the rest at 0 (P-SPACE-AUTHZ
//! decision D6).
//!
//! A lane's chains are stated from this device's snapshot of the loss (ADR
//! 0055 plan slice S46d, design section 5.9, `index::loss_lane_tips`): the
//! greatest position of each it stored when it first stored the loss, one
//! read per chain, never a read of the lane. Content stored since, which may
//! be held on the very statement being written, never raises a cutoff. In
//! the loss's own batch, before the loss is stored, the snapshot is the
//! chains as they stand.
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
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        KEY_BUNDLE_CHUNK_BYTES, KEY_BUNDLE_CHUNK_DEVICES, KEY_BUNDLE_CHUNK_REF_BYTES,
        KEY_GRANT_DEVICES_PER_ACCOUNT, ROOM_SCOPED_CHAIN_CUTOFFS,
        ROOM_SCOPED_KEYS_SEALED_V2_GROUPS, ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES,
    },
    room_permissions::RoomPermissions,
    room_scope::RoomScopeKind,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomObservedUnbanAction, RoomRevocationCutoffAction,
        RoomScopedChainCutoff, RoomScopedChainCutoffs, RoomScopedControlAction,
        RoomScopedDenialAction, RoomScopedDenialKind, decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, ScopedRejectReason};
use hub_store::Store;

use super::{
    ScopedPurgeWindow, ScopedRoomError, ScopedRoomUseCases, authoring, governance, index,
    projection,
};
use crate::StateInvalidationScope;

/// The highest admitted `author_seq` of each chain and the operation there,
/// its tip (ADR 0055 plan slice S46b), keyed exactly as
/// [`RoomScopedChainCutoff::chain`] orders a cutoff list -- the enclosing
/// scope's own chains (`None`) first, then each writer lane by its
/// membership incarnation -- so iterating it yields a canonical list.
pub(super) type ChainHeads =
    BTreeMap<(Option<RoomOperationId>, DeviceId, u32), (u64, RoomOperationId)>;
type ChannelStateAndLanes = (Arc<GovernanceState>, BTreeSet<(AccountId, RoomOperationId)>);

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
    /// incarnation), with a cutoff record in every channel this device sees
    /// where it holds a chain -- see the module doc. Needs `kick`; the owner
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
    /// membership incarnation, if it has one, with a cutoff record in every
    /// channel this device sees where it holds a chain, and refuses it every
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
    /// ending its current membership incarnation with a cutoff of its own
    /// chains, plus its own record in every channel it could see where it
    /// holds a chain -- see the module doc. Needs no permission bit, only a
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

    /// Cuts `subject_account_id`'s use of its latest statement-free loss
    /// (P-SPACE-AUTHZ section 4, "cut [member]'s use of the change"): one
    /// ordinary `REVOCATION_CUTOFF` of that loss in every channel this device
    /// reads where the subject writes a lane the loss takes from and no
    /// record of it is held yet, each stating the subject's lanes there as
    /// this device's snapshot of the loss holds them. Where it lands, the
    /// record decides whatever the subject's anchors say, so a modified
    /// client citing governance from before the loss loses what the loss
    /// took. Committed as one batch; returns the records, none when the
    /// account has no such loss or nothing is left to cut. Each is judged as
    /// it is signed ([`governance::sign`]): refused records are left out.
    pub fn cut_member_use(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let author = self.local_account_authority(room_id)?;
        let account_id = author.account_id();
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let Some(loss_id) = state
            .statement_free_losses_of(subject_account_id)
            .into_iter()
            .max_by_key(|loss_id| (state.created_at(*loss_id).unwrap_or(0), *loss_id))
        else {
            return Ok(Vec::new());
        };
        let taken = state.loss_incarnations(loss_id, subject_account_id);
        let mut records: Vec<SignedRoomScopedOperation> = Vec::new();
        let mut channels = Vec::new();
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            if state.channel_lane_basis(channel_id, account_id).is_none()
                || state
                    .revocation_record(loss_id, channel_id, subject_account_id)
                    .is_some()
            {
                continue;
            }
            let writes = index::channel_lanes(store, room_id, channel_id)?
                .iter()
                .any(|(account, membership)| {
                    *account == subject_account_id && taken.contains(membership)
                });
            if !writes {
                continue;
            }
            let action = RoomRevocationCutoffAction {
                version: WireVersion::new(),
                revocation_id: loss_id,
                subject_account_id,
                cutoffs: loss_cutoffs(
                    store,
                    &state,
                    &records,
                    channel_id,
                    loss_id,
                    subject_account_id,
                )?,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::revocation_cutoff(&action)?;
            let channel = authoring::channel_scope(room_id, channel_id);
            match governance::sign(
                &self.app, device, channel, &author, &control, &records, now_ms,
            ) {
                Ok(record) => {
                    records.push(record);
                    channels.push(channel_id);
                }
                Err(ScopedRoomError::Rejected(_) | ScopedRoomError::Pending { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        if records.is_empty() {
            return Ok(Vec::new());
        }
        let cut: Vec<RoomOperationId> = records
            .iter()
            .map(|record| record.unsigned.operation_id)
            .collect();
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), author);
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        invalidations.extend(channels.into_iter().map(|channel_id| {
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }
        }));
        self.commit_operations(room_id, records, Vec::new(), &authorities, invalidations)?;
        Ok(cut)
    }

    /// Lifts every effective ban of `subject_account_id` this device has
    /// admitted (`OBSERVED_UNBAN`, naming them in ascending id order). Needs
    /// `unban`; refused with [`ScopedRoomError::NotBanned`] when no ban of
    /// the account is in force here. A ban concurrent with this unban, which
    /// it cannot name, stays in force. Restores no membership: the account
    /// joins again only through an invite, join link or approved request
    /// authored after this unban. Returns the unban's own operation id.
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

        let action = RoomObservedUnbanAction {
            version: WireVersion::new(),
            subject_account_id,
            observed_ban_ids: BoundedVec::new(observed)?,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::observed_unban(&action)?;
        let space = authoring::space_scope(room_id);
        let unban = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = unban.unsigned.operation_id;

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
        self.commit_one(room_id, unban, Vec::new(), &authorities, invalidations)?;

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

        // The subject's Space-scope chains are cut at what the denial's own
        // causal past holds (P-SPACE-AUTHZ slice AZ0): it lists none.
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id,
            grant_operation_id,
            cutoffs: BoundedVec::new(Vec::new())?,
            ext: Default::default(),
        };
        let mut control = RoomScopedControlAction::denial(&action)?;
        // P-SPACE-AUTHZ decision D3: a leave states nothing in channels; the
        // leaver's later operations anchor past it and lose everything.
        if kind == RoomScopedDenialKind::MEMBER_LEFT {
            control = control.statement_free();
        }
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
        let manages_channels = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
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
    /// batch (see the module doc): with, in every channel this device can
    /// see, a record of each of their losses that the channel waits on
    /// ([`Self::author_loss_records`]) and, with `rotate` and a line epoch
    /// older than [`IN_BATCH_ROTATION_WINDOW_MS`], the rotation of every
    /// such channel whose current epoch they leave with a device that lost
    /// access ([`Self::rotate_exposed_channel`]). A channel access
    /// revocation is a loss in its own channel only, so that channel is the
    /// only one it visits; the last of `revocations` is always a loss. Whether a channel is seen is read from the
    /// governance before the batch ([`governance::state_before_authored`]), so
    /// a leaver records the channels it held. A deleted channel is
    /// visited not at all, nor is any channel of a deleted Space, so leaving
    /// a deleted Space authors the leave alone (ADR 0055 plan slice S41c):
    /// nothing is written or read there again. `invalidations` are the
    /// revocations' own; each channel a record changes is woken beside them.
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
        mut invalidations: Vec<StateInvalidationScope>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let account_id = author.account_id();
        let revocation_ids: BTreeSet<RoomOperationId> = revocations
            .iter()
            .map(|revocation| revocation.unsigned.operation_id)
            .collect();
        let before = governance::state_before_authored(&self.app, room_id)?;
        let line = loss_line(&before, &revocations);
        let rotate_requested = rotate;
        let rotate = rotate_requested && line_rotation_due(&before, &revocations, now_ms);
        let manages_channels = before
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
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
        // A sync applies the category's (or its own) permission layer, whose
        // loss ids the batch does not name: it records every unrecorded loss
        // in the channel, as a manager's sweep would.
        let record_every_loss = revocations.last().is_some_and(|revocation| {
            matches!(
                decode_room_scoped_control_action(revocation),
                Ok(DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_))
            )
        });
        // P-SPACE-AUTHZ decision D5: a batch past the bound is refused before
        // any record is signed, counted from the records the channels wait on.
        // The sync's own channel is the only one whose layer changed, even
        // when a public channel shares the Space's line.
        let sync_channel = revocations
            .last()
            .and_then(|revocation| revocation.unsigned.id_body.scope.channel_id);
        let mut planned = revocations.len();
        for channel_id in &seen {
            let (state, lanes) = self.fetch_loss_state(room_id, *channel_id)?;
            let unrecorded = state.unrecorded_losses_among(*channel_id, &lanes);
            planned += if record_every_loss && Some(*channel_id) == sync_channel {
                unrecorded.len()
            } else {
                unrecorded
                    .iter()
                    .filter(|(revocation_id, _)| revocation_ids.contains(revocation_id))
                    .count()
            };
            if planned > loss_batch_limit() {
                return Err(loss_batch_too_large(room_id));
            }
        }
        // Every operation of the batch so far, revocations first: what each
        // record and rotation is signed after (`governance::sign`'s batch).
        let mut context = revocations;
        let mut rotated_keys = Vec::new();
        let mut left_exposed = false;
        let mut rotation_budget = loss_batch_limit().saturating_sub(planned);
        let mut seal_budget = MAX_LOSS_BATCH_SEALS;
        let mut byte_budget = MAX_LOSS_BATCH_ROTATION_BYTES;
        let (channels, mut recorded) = (seen.len(), 0);
        for channel_id in seen {
            let all_losses_here = record_every_loss && Some(channel_id) == sync_channel;
            let records = self.author_loss_records(
                device,
                &author,
                channel_id,
                (!all_losses_here).then_some(&revocation_ids),
                &context,
                now_ms,
            )?;
            if !records.is_empty() {
                recorded += records.len();
                context.extend(records);
                invalidations.push(StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                });
            }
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
        tracing::info!(
            room = ?room_id,
            losses = revocation_ids.len(),
            channels,
            recorded,
            "scoped rooms: a loss batch and the channel records it carries"
        );
        if context.len() > loss_batch_limit() {
            return Err(loss_batch_too_large(room_id));
        }
        // SEC-1: a loss leaves the row that makes its rotation owed when this
        // manager asked to rotate but the window held it back, when the batch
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
    /// announcement, a writer-lane opening and one `KEYS_SEALED_V2` per
    /// [`ROOM_SCOPED_KEYS_SEALED_V2_GROUPS`] reading accounts -- read from the
    /// governance alone, before any key is sealed.
    fn rotation_cost_bound(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(usize, usize, usize), ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(rotation_cost_bound_for(&state, channel_id))
    }

    /// Completes, in `channel_id`, every loss whose author could not record
    /// it there (see the module doc's "Channels the author cannot see"): the
    /// send path's hook, which [`Self::refresh_channel_epoch`] runs on a
    /// `manage_channels` holder's device before it rotates, and the sweep's
    /// (`super::sweep`), which names in `revocations` the only ones it
    /// records. The record of each loss the channel's loss state
    /// ([`Self::fetch_loss_state`]) reports unrecorded there is authored from
    /// this device's own store, each after the one before it, and all are
    /// committed in one batch -- leaving out any this device's account does
    /// not stand in the channel to author with effect.
    /// Records nothing on a device whose account holds no access to the
    /// channel: it syncs none of the channel's lanes, so its record would cut
    /// each of them at nothing. Returns whether it
    /// committed any; for the common channel with nothing unrecorded it costs
    /// one registry read and one pass over the governance's losses.
    pub(super) fn complete_loss_records(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        revocations: Option<&BTreeSet<RoomOperationId>>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let (state, lanes) = self.fetch_loss_state(room_id, channel_id)?;
        let unrecorded = state.unrecorded_losses_among(channel_id, &lanes);
        if unrecorded.is_empty() || revocations.is_some_and(BTreeSet::is_empty) {
            return Ok(false);
        }
        let local_account_id = self.local_account_id()?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Ok(false);
        }
        let author = self.local_account_authority(room_id)?;
        let records =
            self.author_loss_records(device, &author, channel_id, revocations, &[], now_ms)?;
        if records.is_empty() {
            return Ok(false);
        }
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        // ADR 0055 plan slice S18: each record decides what its subject did
        // in this channel that was held back, and so its unread count.
        self.commit_operations(
            room_id,
            records,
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
        Ok(true)
    }

    /// Every record `channel_id` waits on of a loss one of `revocations`
    /// brings -- of every loss for `None` -- as `author`'s `device`, each
    /// chained after the one before it and after `batch`, the uncommitted
    /// operations of the same batch in dependency order: one for each
    /// (revocation, subject) pair
    /// [`hub_room::GovernanceState::unrecorded_losses_among`] reports in the
    /// channel's loss state ([`Self::fetch_loss_state`]), which holds `batch`
    /// already, stating the subject's chains as [`loss_cutoffs`] reads them.
    /// Each record is checked by the room's governance as it is signed
    /// ([`governance::sign`]); only the records before the first one it
    /// refuses are kept: a device whose account does not stand in the channel
    /// as a record needs leaves the rest to another.
    fn author_loss_records(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        channel_id: RoomChannelId,
        revocations: Option<&BTreeSet<RoomOperationId>>,
        batch: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        let room_id = author.room_id();
        let store = self.app.store();
        let channel = authoring::channel_scope(room_id, channel_id);
        let (state, lanes) = self.fetch_loss_state(room_id, channel_id)?;
        if state.channel(channel_id).is_none() {
            return Ok(Vec::new());
        }
        let mut context = batch.to_vec();
        let mut records = Vec::new();
        for (revocation_id, subject_account_id) in state.unrecorded_losses_among(channel_id, &lanes)
        {
            if revocations.is_some_and(|revocations| !revocations.contains(&revocation_id)) {
                continue;
            }
            let action = RoomRevocationCutoffAction {
                version: WireVersion::new(),
                revocation_id,
                subject_account_id,
                cutoffs: loss_cutoffs(
                    store,
                    &state,
                    &context,
                    channel_id,
                    revocation_id,
                    subject_account_id,
                )?,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::revocation_cutoff(&action)?;
            let record = match governance::sign(
                &self.app, device, channel, author, &control, &context, now_ms,
            ) {
                Ok(record) => record,
                Err(error @ (ScopedRoomError::Rejected(_) | ScopedRoomError::Pending { .. })) => {
                    // The channel's content of the loss's subject stays held until a record is.
                    tracing::info!(
                        room = ?room_id,
                        channel = ?channel_id,
                        revocation = ?revocation_id,
                        ?error,
                        "scoped rooms: a loss's record in a channel was refused; it waits"
                    );
                    break;
                }
                Err(error) => return Err(error),
            };
            context.push(record.clone());
            records.push(record);
        }
        Ok(records)
    }

    /// What every record of a loss in `channel_id` is decided from (ADR 0055
    /// plan slice S46f): the room's governance, with every record this device
    /// signed and has not committed yet, and every (account, membership
    /// incarnation) whose writer lane there holds content this device stores
    /// ([`index::channel_lanes`]). A subject reading the channel through the
    /// Admin class, a role grant or a grant to everyone holds no grant naming
    /// its lane, so [`hub_room::GovernanceState::unrecorded_losses_among`]
    /// learns its lane from the index. No lane's content is read, so this
    /// costs the same however much a subject wrote.
    pub(super) fn fetch_loss_state(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<ChannelStateAndLanes, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let lanes = index::channel_lanes(self.app.store(), room_id, channel_id)?;
        Ok((state, lanes))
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

/// The cutoffs `channel_id`'s record of the loss `revocation_id` of
/// `subject_account_id` states (see the module doc's "Cutoffs"): the
/// subject's writer lane there of every membership incarnation the loss
/// takes from, as `state`, the room's governance with the batch, reads them
/// (ADR 0055 plan slice S34b), from this device's snapshot of the loss (plan
/// slice S46d, `index::loss_lane_tips`), raised to the subject's operations
/// of `batch` in those lanes -- the keys an ownership transfer seals ahead
/// of itself (plan slices S38 and S46a). The subject's chains in
/// the channel's own authority scope are cut at what the record's causal
/// past holds, which it lists none of (P-SPACE-AUTHZ slice AZ0).
fn loss_cutoffs(
    store: &Store,
    state: &GovernanceState,
    batch: &[SignedRoomScopedOperation],
    channel_id: RoomChannelId,
    revocation_id: RoomOperationId,
    subject_account_id: AccountId,
) -> Result<RoomScopedChainCutoffs, ScopedRoomError> {
    let room_id = state.room_id();
    let mut heads = ChainHeads::new();
    // Only the lanes this loss takes from: an earlier incarnation's lane
    // stays under the cutoff of the denial that ended it.
    let incarnations = state.loss_incarnations(revocation_id, subject_account_id);
    let lane_tips = index::loss_lane_tips(
        store,
        room_id,
        revocation_id,
        channel_id,
        subject_account_id,
        &incarnations,
    )?;
    for (membership, device_id, generation, author_seq, tip) in lane_tips {
        heads.insert((Some(membership), device_id, generation), (author_seq, tip));
    }
    for operation in batch {
        let body = &operation.unsigned.id_body;
        let lane = body.scope;
        let Some(membership) = lane.authority_grant_id else {
            continue;
        };
        let in_lane = lane.kind == RoomScopeKind::WRITER_LANE
            && lane.channel_id == Some(channel_id)
            && body.author_account_id == subject_account_id
            && incarnations.contains(&membership);
        if in_lane {
            let tip = (body.author_seq, operation.unsigned.operation_id);
            let chain = (
                Some(membership),
                body.author_device_id,
                body.author_device_generation,
            );
            heads
                .entry(chain)
                .and_modify(|head| *head = (*head).max(tip))
                .or_insert(tip);
        }
    }
    Ok(lane_cutoffs(heads))
}

/// `heads`, the subject's lane chains, as a cutoff list strictly ascending by
/// chain. Past [`ROOM_SCOPED_CHAIN_CUTOFFS`] chains it keeps those with the
/// highest tips and leaves the rest out, which cuts them at 0 (P-SPACE-AUTHZ
/// decision D6): a record never fails for an account that re-paired its
/// devices over and over.
pub(super) fn lane_cutoffs(heads: ChainHeads) -> RoomScopedChainCutoffs {
    let mut chains: Vec<RoomScopedChainCutoff> = heads
        .into_iter()
        .map(|(chain, (author_seq, last_operation_id))| {
            let (writer_membership_operation_id, device_id, device_generation) = chain;
            RoomScopedChainCutoff {
                writer_membership_operation_id,
                device_id,
                device_generation,
                author_seq,
                last_operation_id,
            }
        })
        .collect();
    if chains.len() > ROOM_SCOPED_CHAIN_CUTOFFS {
        chains.sort_unstable_by_key(|cutoff| {
            std::cmp::Reverse((cutoff.author_seq, cutoff.last_operation_id))
        });
        chains.truncate(ROOM_SCOPED_CHAIN_CUTOFFS);
        chains.sort_unstable_by_key(RoomScopedChainCutoff::chain);
    }
    BoundedVec::new(chains).expect("at most ROOM_SCOPED_CHAIN_CUTOFFS chains")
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
    let groups = readers.div_ceil(ROOM_SCOPED_KEYS_SEALED_V2_GROUPS);
    let ops = 2 + usize::from(state.channel_audience(channel_id).is_some()) + groups;
    let seals = readers.saturating_mul(KEY_GRANT_DEVICES_PER_ACCOUNT);
    let bundle =
        super::key_bundle::BUNDLE_ROTATIONS_ENABLED && readers > ROOM_SCOPED_KEYS_SEALED_V2_GROUPS;
    let bytes = if bundle {
        let chunks = seals.div_ceil(KEY_BUNDLE_CHUNK_DEVICES);
        1 + 6 * 32
            + 5
            + 3
            + 2
            + chunks * KEY_BUNDLE_CHUNK_REF_BYTES
            + chunks * KEY_BUNDLE_CHUNK_BYTES
    } else {
        groups * ROOM_SCOPED_WRITER_KEYS_SEALED_V2_ACTION_BYTES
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
