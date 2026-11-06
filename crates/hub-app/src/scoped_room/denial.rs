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
//! ([`governance::sign`]). A kick, a ban or a role or Admin
//! loss by a `manage_channels` holder also rotates the key of every channel
//! it reads whose current epoch the loss leaves with a device that lost
//! access -- a denied member, the holder of a role a channel grant names, a
//! removed Admin in a private channel -- each rotation chained after that
//! channel's records (ADR 0055 plan slices S32 and S34d; see
//! `super::epoch_rotation`), so nothing written there from then on is
//! readable to the subject. Any other loss leaves the rotation to a
//! `manage_channels` holder's sweep or send path, as a leave does.
//! Everything commits in one batch, so this device never holds a revocation
//! without the records and rotations it wrote for it.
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
//! # Device losses
//!
//! A device the account revoked keeps signing under an older manifest, which
//! every peer's historical signer check accepts (ADR 0055 plan slice S37g,
//! owner decision 88). A loss of it states the device's chains as its author
//! had admitted them, and concurrent statements intersect, so a device of
//! the account states one only once it has caught up: once its last digest
//! exchange with a peer of another account, on the Space's topic and on the
//! topic of every channel it reads that another account reads too, found it
//! holding every head that peer held
//! ([`super::registry::ScopedRoomRuntime::note_digest_exchange`]) -- every
//! such channel, not only those where this store already holds a chain of
//! the revoked device: a restored device that has pulled the Space's
//! governance but not yet a channel cannot know what the device wrote there,
//! and a loss stated then would cut it for every member (0.0.1 test #63) -- a
//! sibling's digest never counts, since a fresh device of the account can
//! be as far behind as this one, and a channel only its own account reads
//! never gets another account's digest. It checks as such an equal digest arrives
//! (`super::sync`) and as its own account's authority changes
//! (`super::sweep`), so a device already caught up states the loss the
//! moment it learns of the revocation, and one that is not, the revoking
//! device or a recovered one, once it has synced
//! ([`ScopedRoomUseCases::complete_caught_up_device_losses`]). It states the
//! loss of each revoked device of its account that holds a chain anywhere in
//! the Space and has no loss there yet: one `DEVICE_REVOKED` per device,
//! naming the manifest it signs under and the device's Space-scope chain as
//! this device had admitted it, after every head of the scope, committed as
//! one loss batch with its record in every channel this device reads where
//! the account holds a chain, stating that device's chains there alone -- so
//! no channel holds the loss without its record. A channel the loss reaches
//! later, caught up, is recorded then; one its account no longer reads, by a
//! `manage_channels` holder's sweep or send path, as every other loss's is.
//! The rotation away from the revoked device is the sweep's, as it was
//! before any loss (`super::epoch_rotation`'s "Devices").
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
    limits::{ROOM_SCOPED_CHAIN_CUTOFFS, ROOM_SCOPED_KEYS_SEALED_V2_GROUPS},
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        RoomDeviceRevokedAction, RoomObservedUnbanAction, RoomRevocationCutoffAction,
        RoomScopedChainCutoff, RoomScopedChainCutoffs, RoomScopedControlAction,
        RoomScopedDenialAction, RoomScopedDenialKind,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, ScopedRejectReason};
use hub_store::Store;

use super::{
    ScopedPurgeWindow, ScopedRoomError, ScopedRoomUseCases, authoring,
    epoch_rotation::AccountDevices, governance, index, projection,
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

impl ScopedRoomUseCases {
    /// Kicks `subject_account_id` (`GRANT_REVOKED` of its current membership
    /// incarnation), with a cutoff record in every channel this device sees
    /// where it holds a chain and a new key epoch in every channel it could
    /// read -- see the module doc. Needs `kick`; the owner can never be
    /// kicked, nor can an account that is not currently a member. Returns
    /// the kick's own operation id.
    pub fn kick_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.denial_and_rotations(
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
    /// channel this device sees where it holds a chain and a new key epoch in
    /// every channel it could read, and refuses it every join -- invite,
    /// join link or approved request -- until an unban observes this ban.
    /// Needs `ban`; the account need not be a member, but the owner can
    /// never be banned and an account already banned is refused
    /// ([`ScopedRoomError::AccountBanned`]). With `purge`, the same batch
    /// also purges the account's messages within that window
    /// (P-MODERATION-SCALE, `super::purge`), which needs
    /// `delete_others_messages` as well and is refused before anything is
    /// signed without it. Returns the ban's own operation id, the one an
    /// unban names.
    pub fn ban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        purge: Option<ScopedPurgeWindow>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.denial_and_rotations(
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
    /// the account can join again through a fresh invite. It rotates no
    /// key, which the leaver cannot do: a `manage_channels` holder's device
    /// rotates each channel the leaver could read before it next writes
    /// there (ADR 0055 plan slice S32, `super::epoch_rotation`). Returns the
    /// leave's own operation id.
    pub fn leave_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::MEMBER_LEFT,
            account_id,
            None,
            now_ms,
        )
        .map(|(operation_id, _)| operation_id)
    }

    /// A kick or a ban ([`Self::author_denial`]), then -- once its batch,
    /// with every rotation that fit, committed and the room's lock is free
    /// -- each channel it left exposed past the batch's bound, in batches
    /// of their own ([`Self::rotate_left_exposed`]).
    fn denial_and_rotations(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        kind: RoomScopedDenialKind,
        subject_account_id: AccountId,
        purge: Option<ScopedPurgeWindow>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let (operation_id, left_exposed) =
            self.author_denial(device, room_id, kind, subject_account_id, purge, now_ms)?;
        if left_exposed {
            self.rotate_left_exposed(device, room_id, now_ms);
        }
        Ok(operation_id)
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
    /// ([`Self::author_loss_batch`]) that, for a kick or a ban by a
    /// `manage_channels` holder, also rotates every channel it leaves
    /// exposed.
    /// Also returns whether channels were left exposed past the batch's
    /// bound, which [`Self::denial_and_rotations`] then rotates.
    fn author_denial(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        kind: RoomScopedDenialKind,
        subject_account_id: AccountId,
        purge: Option<ScopedPurgeWindow>,
        now_ms: u64,
    ) -> Result<(RoomOperationId, bool), ScopedRoomError> {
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
        // ADR 0055 plan slice S32: a kick or ban by a `manage_channels`
        // holder also rotates, in this same batch, every channel whose
        // current epoch the denial leaves with a device that lost access
        // (see `super::epoch_rotation`); a leave cannot, and a kick or ban
        // by anyone else is rotated in a holder's send path.
        let manages_channels = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let rotate = kind != RoomScopedDenialKind::MEMBER_LEFT && manages_channels;
        let left_exposed = self.author_loss_batch(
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

        Ok((denial_operation_id, left_exposed))
    }

    /// What this device owes `room_id` of its own account's revoked devices
    /// once caught up (ADR 0055 plan slice S37g, owner decision 88; see the
    /// module doc's "Device losses"): their losses with their records
    /// ([`Self::state_device_losses`]), then the records of their losses in
    /// the channels caught up since ([`Self::record_own_device_losses`]).
    /// Nothing while the account has no revoked device or this device is no
    /// active one of it. Run by `super::sync` on each equal digest from a
    /// peer of another account and by `super::sweep` as the account's
    /// authority changes. Takes the room lock. Returns whether it committed
    /// anything; an account without a revoked device pays one lookup of its
    /// cached authority.
    pub(super) fn complete_caught_up_device_losses(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let author = self.local_account_authority(room_id)?;
        let devices = AccountDevices::of(&author);
        let active = devices
            .active
            .contains(&(device.device_id(), device.generation()));
        if devices.inactive.is_empty() || !active {
            return Ok(false);
        }
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let stated = self.state_device_losses(device, &author, &devices.inactive, now_ms)?;
        let recorded = self.record_own_device_losses(device, &author, now_ms)?;
        Ok(stated || recorded)
    }

    /// States, in `author`'s Space, the loss of every device of `inactive`,
    /// its account's revoked devices, that holds a chain anywhere in the Space
    /// this store knows ([`wrote_in_space`]) and has no loss there yet -- once
    /// this device has caught up on the Space and on every channel a loss
    /// waits for ([`Self::caught_up_on_channels`]), whatever this store holds
    /// of the device's chains there: one `DEVICE_REVOKED` per
    /// such device, naming `author`'s current manifest and the device's
    /// Space-scope chain as this device's store holds it, each after the one
    /// before it and the first after every head of the scope. The losses up
    /// to the first one the room's governance refuses commit as one loss batch
    /// ([`Self::author_loss_batch`]) with their record in every channel this
    /// device reads that waits on one. Nothing while its account is no member
    /// of the Space or the Space is deleted. The caller holds the room lock.
    fn state_device_losses(
        &self,
        device: &DeviceKeyBundle,
        author: &Arc<AcceptedRoomAccountAuthority>,
        inactive: &BTreeSet<(DeviceId, u32)>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let room_id = author.room_id();
        let account_id = author.account_id();
        let store = self.app.store();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(account_id) || state.is_archived() {
            return Ok(false);
        }
        let unlost: Vec<(DeviceId, u32)> = inactive
            .iter()
            .copied()
            .filter(|(device_id, generation)| {
                !state.device_lost(account_id, *device_id, *generation)
            })
            .collect();
        let runtime = &self.app.scoped_room_runtime;
        if unlost.is_empty() || !runtime.caught_up(room_id, derive_room_scope_id(&space)?) {
            return Ok(false);
        }
        // A channel this device has not caught up on may hold a chain of the device it does not
        // know of yet, which the loss would cut: every channel a loss waits for is waited for.
        let channels: BTreeSet<RoomChannelId> =
            state.channels().map(|(channel_id, _)| channel_id).collect();
        if !self.caught_up_on_channels(room_id, account_id, &channels)? {
            return Ok(false);
        }
        let known = store.room_scoped_known_scopes(room_id)?;
        let mut losses = Vec::new();
        for (device_id, generation) in unlost {
            let device_chain = (device_id, generation);
            if !wrote_in_space(store, room_id, account_id, device_chain, &known)? {
                continue;
            }
            // The device's Space-scope chain is cut at what the loss's own
            // causal past holds (P-SPACE-AUTHZ slice AZ0).
            let action = RoomDeviceRevokedAction {
                version: WireVersion::new(),
                subject_account_id: account_id,
                device_id,
                device_generation: generation,
                revoking_manifest_id: author.current_manifest().manifest_id,
                cutoffs: BoundedVec::new(Vec::new())?,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::device_revoked(&action)?;
            match governance::sign(&self.app, device, space, author, &control, &losses, now_ms) {
                Ok(loss) => losses.push(loss),
                Err(ScopedRoomError::Rejected(_) | ScopedRoomError::Pending { .. }) => break,
                Err(error) => return Err(error),
            }
        }
        if losses.is_empty() {
            return Ok(false);
        }
        tracing::info!(
            room = ?room_id,
            losses = losses.len(),
            "scoped rooms: caught up on the Space; stating the losses of the account's removed              devices"
        );
        self.author_loss_batch(
            device,
            Arc::clone(author),
            losses,
            false,
            vec![StateInvalidationScope::Space { room_id }],
            now_ms,
        )?;
        Ok(true)
    }

    /// Whether this device has caught up on each of `channels` of `room_id`
    /// a loss of a device of `account_id` waits for: its last digest exchange
    /// with a peer of another account found it holding every head that peer
    /// held of the channel's topic. Only a channel it reads as `account_id`
    /// that another account reads too waits so: one only its own account
    /// reads never gets such a digest, and the device's chain there is the
    /// account's own to know. A deleted channel is owed no record, so it
    /// counts for nothing.
    fn caught_up_on_channels(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        channels: &BTreeSet<RoomChannelId>,
    ) -> Result<bool, ScopedRoomError> {
        let runtime = &self.app.scoped_room_runtime;
        let state = governance::state(&self.app, room_id)?;
        for channel_id in channels {
            let channel = authoring::channel_scope(room_id, *channel_id);
            let readers = state.channel_readers(*channel_id);
            let waits = readers.contains(&account_id)
                && readers.iter().any(|reader| *reader != account_id)
                && !state.is_channel_archived(*channel_id);
            if waits && !runtime.caught_up(room_id, derive_room_scope_id(&channel)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Records, as `author`'s `device`, every loss of one of its account's
    /// own devices that a channel it caught up on since has no record of yet
    /// -- one the loss reached after its batch, say a channel the account
    /// came to read -- stating that device's chains there as this device's
    /// store holds them, with any standing, since an account states its own
    /// devices' chains ([`Self::complete_loss_records`]). Nothing while the
    /// Space holds no loss of one of the account's devices. The caller holds
    /// the room lock.
    fn record_own_device_losses(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let room_id = author.room_id();
        let account_id = author.account_id();
        let state = governance::state(&self.app, room_id)?;
        if !state
            .device_losses()
            .any(|(_, loss)| loss.subject_account_id == account_id)
        {
            return Ok(false);
        }
        let runtime = &self.app.scoped_room_runtime;
        let mut recorded = false;
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            let channel = authoring::channel_scope(room_id, channel_id);
            if !runtime.caught_up(room_id, derive_room_scope_id(&channel)?) {
                continue;
            }
            let state = governance::state(&self.app, room_id)?;
            let own = own_unrecorded_device_losses(&state, channel_id, account_id);
            if !own.is_empty() {
                recorded |=
                    self.complete_loss_records(device, room_id, channel_id, Some(&own), now_ms)?;
            }
        }
        Ok(recorded)
    }

    /// Commits `revocations` -- Space-scope operations `author`'s `device`
    /// signed and checked, each after the one before it, or one channel's
    /// access revocation (ADR 0055 plan slice S34d), and for an ownership
    /// transfer (plan slice S38) the keys sealed ahead of it -- as one loss
    /// batch (see the module doc): with, in every channel this device can
    /// see, a record of each of their losses that the channel waits on
    /// ([`Self::author_loss_records`]) and then, with `rotate`, the rotation
    /// of every such channel whose current epoch they leave with a device
    /// that lost access ([`Self::rotate_exposed_channel`]). A channel access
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
    /// nothing (P-SPACE-AUTHZ decision D5). The rotations are counted before
    /// they are sealed: those that would take the batch past the bound are
    /// left out, and `true` says some were, for the caller to rotate after,
    /// each in a batch of its own ([`Self::rotate_left_exposed`]).
    pub(super) fn author_loss_batch(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        revocations: Vec<SignedRoomScopedOperation>,
        rotate: bool,
        mut invalidations: Vec<StateInvalidationScope>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let room_id = author.room_id();
        let account_id = author.account_id();
        let revocation_ids: BTreeSet<RoomOperationId> = revocations
            .iter()
            .map(|revocation| revocation.unsigned.operation_id)
            .collect();
        let before = governance::state_before_authored(&self.app, room_id)?;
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
        // P-SPACE-AUTHZ decision D5: a batch past the bound is refused before
        // any record is signed, counted from the records the channels wait on.
        let mut planned = revocations.len();
        for channel_id in &seen {
            let (state, lanes) = self.fetch_loss_state(room_id, *channel_id)?;
            planned += state
                .unrecorded_losses_among(*channel_id, &lanes)
                .iter()
                .filter(|(revocation_id, _)| revocation_ids.contains(revocation_id))
                .count();
            if planned > loss_batch_limit() {
                return Err(loss_batch_too_large(room_id));
            }
        }
        // Every operation of the batch so far, revocations first: what each
        // record and rotation is signed after (`governance::sign`'s batch).
        let mut context = revocations;
        let mut rotated_keys = Vec::new();
        let mut left_exposed = false;
        // What the records leave of the bound, for the rotations.
        let mut rotation_budget = loss_batch_limit().saturating_sub(planned);
        let (channels, mut recorded) = (seen.len(), 0);
        for channel_id in seen {
            let records = self.author_loss_records(
                device,
                &author,
                channel_id,
                Some(&revocation_ids),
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
            // opening and one seal per group of readers' accounts.
            let rotates_here = rotate
                && !left_exposed
                && self.rotation_ops_bound(room_id, channel_id)? <= rotation_budget;
            left_exposed |= rotate && !rotates_here;
            if rotates_here
                && let Some(epoch) = self.rotate_exposed_channel(
                    device, &author, room_id, channel_id, &context, now_ms,
                )?
            {
                rotation_budget = rotation_budget.saturating_sub(epoch.operations.len());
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
        // The rotations are not counted ahead; a batch they take past the
        // bound is refused as well, the room's lock dropping what it signed.
        if context.len() > loss_batch_limit() {
            return Err(loss_batch_too_large(room_id));
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), author);
        self.commit_operations(room_id, context, Vec::new(), &authorities, invalidations)?;
        for (epoch_id, epoch_key) in rotated_keys {
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, epoch_key);
        }
        Ok(left_exposed)
    }

    /// The most operations rotating `channel_id` now authors: its
    /// announcement, a writer-lane opening and one `KEYS_SEALED_V2` per
    /// [`ROOM_SCOPED_KEYS_SEALED_V2_GROUPS`] reading accounts -- read from the
    /// governance alone, before any key is sealed.
    fn rotation_ops_bound(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<usize, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let readers = state
            .members()
            .filter(|(account_id, _)| state.channel_lane_basis(channel_id, *account_id).is_some())
            .count();
        Ok(
            2 + usize::from(state.channel_audience(channel_id).is_some())
                + readers.div_ceil(ROOM_SCOPED_KEYS_SEALED_V2_GROUPS),
        )
    }

    /// Rotates, one channel per batch and each under the room lock of its
    /// own, every channel of `room_id` a loss batch left exposed past its
    /// bound ([`Self::author_loss_batch`]). Each batch rotates for every
    /// loss pending when it starts, so a ban wave issued meanwhile shares
    /// the next rotation of each channel left. A channel that fails is
    /// logged and left to the send path and the sweep, which rotate it too.
    pub(super) fn rotate_left_exposed(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) {
        let channel_ids = match projection::known_channel_ids(&self.app, room_id) {
            Ok(channel_ids) => channel_ids,
            Err(error) => {
                tracing::warn!(room = ?room_id, ?error, "scoped loss: listing channels to rotate failed");
                return;
            }
        };
        for channel_id in channel_ids {
            if let Err(error) =
                self.refresh_channel_epoch_under_room_lock(device, room_id, channel_id, now_ms)
            {
                tracing::warn!(
                    room = ?room_id,
                    channel = ?channel_id,
                    ?error,
                    "scoped loss: rotating a channel left exposed failed"
                );
            }
        }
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
    /// each of them at nothing. For every loss (`None`, the send path), a
    /// device loss whose account still reads the channel is left to that
    /// account's own devices (ADR 0055 plan slice S37g), which record their
    /// device's chains once they caught up on the channel, and which alone
    /// the room's governance lets record it there. Returns whether it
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
        // ADR 0055 plan slice S37g: a device loss whose account still reads
        // the channel is that account's own devices' to record.
        let own_account_records = |loss: &(RoomOperationId, AccountId)| {
            let (revocation_id, subject_account_id) = *loss;
            state.device_loss(revocation_id).is_some()
                && state
                    .channel_lane_basis(channel_id, subject_account_id)
                    .is_some()
        };
        let owed: Option<BTreeSet<RoomOperationId>> =
            (revocations.is_none() && unrecorded.iter().any(own_account_records)).then(|| {
                unrecorded
                    .iter()
                    .filter(|loss| !own_account_records(loss))
                    .map(|(revocation_id, _)| *revocation_id)
                    .collect()
            });
        let revocations = owed.as_ref().or(revocations);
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

/// Every loss of a device of `account_id`, this device's own account, that
/// `state`, the room's governance, holds with no record in `channel_id` yet
/// (ADR 0055 plan slice S37g): the ones the account may owe a record there
/// of its own device's chains, as a leaver states its own. Reads only the
/// governance's device losses and records, so a channel owing none costs no
/// read of its lanes.
fn own_unrecorded_device_losses(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> BTreeSet<RoomOperationId> {
    state
        .device_losses()
        .filter(|(loss_id, loss)| {
            loss.subject_account_id == account_id
                && state
                    .revocation_record(*loss_id, channel_id, account_id)
                    .is_none()
        })
        .map(|(loss_id, _)| loss_id)
        .collect()
}

/// Whether `device` of `account_id` authored anything this store admitted in `room_id` (ADR
/// 0055 plan slice S37g): a device that never wrote in a Space is owed no loss there. Its Space
/// scope, then each channel's authority scope or writer lane of the account among `known`, the
/// room's known scopes; one point read of the device's chain tip in each.
fn wrote_in_space(
    store: &Store,
    room_id: RoomId,
    account_id: AccountId,
    (device_id, generation): (DeviceId, u32),
    known: &[RoomScopeIdBody],
) -> Result<bool, ScopedRoomError> {
    let holds = |scope: RoomScopeIdBody| -> Result<bool, ScopedRoomError> {
        let (_, previous) =
            authoring::next_author_step(store, scope, account_id, device_id, generation)?;
        Ok(previous.is_some())
    };
    if holds(authoring::space_scope(room_id))? {
        return Ok(true);
    }
    for scope in known {
        let channel_scope = scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
            || (scope.kind == RoomScopeKind::WRITER_LANE
                && scope.subject_account_id == Some(account_id));
        if channel_scope && scope.channel_id.is_some() && holds(*scope)? {
            return Ok(true);
        }
    }
    Ok(false)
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
/// of itself (plan slices S38 and S46a). A device loss's record (plan slice
/// S37g) states the revoked device's chains alone. The subject's chains in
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
    let device = state
        .device_loss(revocation_id)
        .map(|loss| (loss.device_id, loss.device_generation));
    let lane_tips = index::loss_lane_tips(
        store,
        room_id,
        revocation_id,
        channel_id,
        subject_account_id,
        &incarnations,
        device,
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
    if let Some(device) = device {
        heads.retain(|(_, device_id, generation), _| (*device_id, *generation) == device);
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
