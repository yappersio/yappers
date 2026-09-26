//! Kick, ban, unban and leave (ADR 0055 plan slice S31b, owner decision 28),
//! and the loss batches every revocation of a permission is authored in
//! (plan slice S34a, owner decision 33): the app half of the Space denials
//! and channel records plan slices S31a and S34a's reducer folds.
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
//! role's bits, a mask reduction the dropped ones from every holder, and a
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
//! ([`hub_room::ScopedSpaceState::unrecorded_losses`]). A lane no grant
//! names -- one written through the Admin class, a role grant or a grant to
//! everyone -- shows only in a fold that holds it, so a channel's losses are
//! decided in its loss fold, which adds the writer lanes there of the
//! losses' subjects ([`ScopedRoomUseCases::fetch_loss_state`]). The reducer admits a
//! record by the revocation's own author without `manage_channels` (ADR
//! 0055 plan slice S33b), so a moderator whose roles give it `kick`, `ban`
//! or `manage_roles` records exactly as the owner does, and a leaver states
//! its own chains. Each record takes this device's next step in its
//! channel's scope, naming that scope's heads alone -- a channel's operation
//! never names one of the Space's -- and a channel's records are checked
//! together, in one fold that holds the revocations too
//! ([`authoring::fetch_state_with`]), so a loss with many subjects costs each
//! channel two folds, not one per subject. A kick, a ban or a role or Admin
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
//! ([`hub_room::ScopedSpaceState::unrecorded_losses`]), all in one batch
//! ([`ScopedRoomUseCases::complete_loss_records`]). Every such device also
//! sweeps the channels a loss it admitted from elsewhere touches (ADR 0055
//! plan slice S34d, `super::sweep`), recording there only the losses whose
//! author does not read the channel, so a record never waits for a send.
//!
//! # Cutoffs
//!
//! A revocation states what its author had admitted, chain by chain: each
//! chain's cutoff is the highest `author_seq` of that chain in this device's
//! durable store or in the batch before it. A denial lists the subject's
//! Space-scope chains; a channel's record lists the subject's chains in that
//! channel's authority scope and every writer lane there of a membership
//! incarnation the loss takes from
//! ([`hub_room::ScopedSpaceState::loss_incarnations`]; ADR 0055 plan slice
//! S34b, owner decision 31) -- an earlier incarnation's lanes stay under the
//! denial that ended them, and leaving them out keeps a record within
//! [`hub_core::limits::ROOM_SCOPED_CHAIN_CUTOFFS`], two chains per device. A
//! chain nothing admitted here is not listed, which cuts it at 0: whatever
//! the subject did there that this device had not seen loses what the loss
//! took, and a message stays shown iff it is at or below its lane's cutoff.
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

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomObservedUnbanAction, RoomRevocationCutoffAction, RoomScopedChainCutoff,
        RoomScopedChainCutoffs, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, ScopedRejectReason, ScopedSpaceState};
use hub_store::Store;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, projection, require_admit};
use crate::StateInvalidationScope;

/// The highest admitted `author_seq` of each chain, keyed exactly as
/// [`RoomScopedChainCutoff::chain`] orders a cutoff list -- the enclosing
/// scope's own chains (`None`) first, then each writer lane by its
/// membership incarnation -- so iterating it yields a canonical list.
type ChainHeads = BTreeMap<(Option<RoomOperationId>, DeviceId, u32), u64>;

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
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id,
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
    /// ([`ScopedRoomError::AccountBanned`]). Returns the ban's own operation
    /// id, the one an unban names.
    pub fn ban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            subject_account_id,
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
            now_ms,
        )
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
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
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
        };
        let control = RoomScopedControlAction::observed_unban(&action)?;
        let unban = sign_next_governance(
            store,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = unban.unsigned.operation_id;
        require_admit(&state, &unban)?;

        // An unban changes who may join this Space. The lanes of an
        // incarnation a ban ended stay cut, but a lane no denial ended is
        // held back only while a ban of its author is in force, so every
        // channel is woken -- as for an unban admitted from elsewhere
        // (`admission`'s own invalidations).
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        for channel_id in projection::known_channel_ids(store, room_id)? {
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
    fn author_denial(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        kind: RoomScopedDenialKind,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let grant_operation_id =
            denial_incarnation(&state, room_id, kind, account_id, subject_account_id)?;

        let mut space_heads = ChainHeads::new();
        record_chain_heads(
            &mut space_heads,
            &authoring::fetch_scope_operations(store, space)?,
            subject_account_id,
            None,
        );
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id,
            grant_operation_id,
            cutoffs: chain_cutoffs(space_heads)?,
        };
        let control = RoomScopedControlAction::denial(&action)?;
        let denial = sign_next_governance(
            store,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let denial_operation_id = denial.unsigned.operation_id;
        require_admit(&state, &denial)?;

        // ADR 0055 plan slice S18: the denial changes this Space's own
        // member list; a leave also takes the Space off the leaver's own
        // Space list.
        let mut invalidations = Vec::new();
        if kind == RoomScopedDenialKind::MEMBER_LEFT {
            invalidations.push(StateInvalidationScope::SpaceList);
        }
        invalidations.push(StateInvalidationScope::Space { room_id });
        // ADR 0055 plan slice S32: a kick or ban by a `manage_channels`
        // holder also rotates, in this same batch, every channel whose
        // current epoch the denial leaves with a device that lost access
        // (see `super::epoch_rotation`); a leave cannot, and a kick or ban
        // by anyone else is rotated in a holder's send path.
        let manages_channels = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let rotate = kind != RoomScopedDenialKind::MEMBER_LEFT && manages_channels;
        self.author_loss_batch(
            device,
            local_authority,
            vec![denial],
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
    /// access revocation (ADR 0055 plan slice S34d) -- as one loss batch (see
    /// the module doc): with, in every channel this device can see, a record
    /// of each of their losses that the channel waits on
    /// ([`Self::author_loss_records`]) and then, with `rotate`, the rotation
    /// of every such channel whose current epoch they leave with a device
    /// that lost access ([`Self::rotate_exposed_channel`]). A channel access
    /// revocation is a loss in its own channel only, so that channel is the
    /// only one it visits. Whether a channel is seen is read from before the
    /// batch, so a leaver records the channels it held. A deleted channel is
    /// visited not at all, nor is any channel of a deleted Space, so leaving
    /// a deleted Space authors the leave alone (ADR 0055 plan slice S41c):
    /// nothing is written or read there again. `invalidations` are the
    /// revocations' own; each channel a record changes is woken beside them.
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
        let store = self.app.store();
        let space = authoring::space_scope(room_id);
        let revocation_ids: BTreeSet<RoomOperationId> = revocations
            .iter()
            .map(|revocation| revocation.unsigned.operation_id)
            .collect();
        let channel_ids = match revocations
            .first()
            .and_then(|revocation| revocation.unsigned.id_body.scope.channel_id)
        {
            Some(channel_id) => vec![channel_id],
            None => projection::known_channel_ids(store, room_id)?,
        };
        let mut channel_operations = Vec::new();
        let mut rotated_keys = Vec::new();
        for channel_id in channel_ids {
            let channel = authoring::channel_scope(room_id, channel_id);
            let mut context = revocations.clone();
            let before = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
            // ADR 0055 plan slice S41c: a deleted channel, and every channel
            // of a deleted Space, is owed no record and no rotation.
            if before.is_archived() || before.is_channel_archived(channel_id) {
                continue;
            }
            let sees_channel = before.channel_lane_basis(channel_id, account_id).is_some();
            if sees_channel {
                let records = self.author_loss_records(
                    device,
                    &author,
                    channel_id,
                    Some(&revocation_ids),
                    &context,
                    now_ms,
                )?;
                if !records.is_empty() {
                    context.extend(records);
                    invalidations.push(StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    });
                }
            }
            if rotate
                && sees_channel
                && let Some(epoch) = self.rotate_exposed_channel(
                    device, &author, room_id, channel_id, &context, now_ms,
                )?
            {
                context.extend(epoch.operations);
                rotated_keys.push((epoch.epoch_id, epoch.epoch_key));
            }
            // Everything but the revocations, which lead the batch.
            channel_operations.extend(context.into_iter().skip(revocations.len()));
        }

        let mut operations = revocations;
        operations.extend(channel_operations);
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), author);
        self.commit_operations(room_id, operations, Vec::new(), &authorities, invalidations)?;
        for (epoch_id, epoch_key) in rotated_keys {
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, epoch_key);
        }
        Ok(())
    }

    /// Completes, in `channel_id`, every loss whose author could not record
    /// it there (see the module doc's "Channels the author cannot see"): the
    /// send path's hook, which [`Self::refresh_channel_epoch`] runs on a
    /// `manage_channels` holder's device before it rotates, and the sweep's
    /// (`super::sweep`), which names in `revocations` the only ones it
    /// records. The record of each loss the channel's loss fold
    /// ([`Self::fetch_loss_state`]) reports unrecorded there is authored from
    /// this device's own store, each after the one before it, and all are
    /// committed in one batch -- leaving out any this device's account does
    /// not stand in the channel to author with effect.
    /// Records nothing on a device whose account holds no access to the
    /// channel: it syncs none of the channel's lanes, so its record would cut
    /// each of them at nothing. Returns whether it committed any; for the
    /// common channel with nothing unrecorded it costs one registry read and
    /// one pass over the fold's losses.
    pub(super) fn complete_loss_records(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        revocations: Option<&BTreeSet<RoomOperationId>>,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let (_, state) = self.fetch_loss_state(room_id, channel_id, revocations, &[])?;
        if state.unrecorded_losses(channel_id).is_empty() {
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
    /// chained after the one before it: one for each (revocation, subject)
    /// pair [`hub_room::ScopedSpaceState::unrecorded_losses`] reports in the
    /// channel's loss fold with `batch`, the uncommitted operations they
    /// follow in dependency order ([`Self::fetch_loss_state`]), stating the
    /// subject's chains as [`loss_cutoffs`] reads them. However many subjects
    /// a loss has, this folds the channel twice: once to find the losses,
    /// once more to check every record against the ones before it. Only the
    /// records up to the first one without effect are kept: a device whose
    /// account does not stand in the channel as a record needs leaves the
    /// rest to another.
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
        let (scopes, state) = self.fetch_loss_state(room_id, channel_id, revocations, batch)?;
        if state.channel(channel_id).is_none() {
            return Ok(Vec::new());
        }
        let channel_operations = authoring::fetch_scope_operations(store, channel)?;
        let mut context = batch.to_vec();
        let mut records = Vec::new();
        for (revocation_id, subject_account_id) in state.unrecorded_losses(channel_id) {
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
                    &channel_operations,
                    &context,
                    channel_id,
                    revocation_id,
                    subject_account_id,
                )?,
            };
            let control = RoomScopedControlAction::revocation_cutoff(&action)?;
            let record =
                sign_next_governance(store, device, channel, author, &control, &context, now_ms)?;
            context.push(record.clone());
            records.push(record);
        }
        if records.is_empty() {
            return Ok(records);
        }
        let checked = authoring::fetch_state_with(&self.app, room_id, &scopes, &context)?;
        let kept = records
            .iter()
            .take_while(|record| checked.is_effective(record.unsigned.operation_id))
            .count();
        records.truncate(kept);
        Ok(records)
    }

    /// The fold every record of a loss in `channel_id` is decided from --
    /// its Space and authority scopes with `batch`, plus the writer lanes
    /// there of the losses' subjects ([`loss_lanes`]) -- and the scopes it
    /// folds. A subject reading the channel through the Admin class, a role
    /// grant or a grant to everyone holds no grant naming its lane, so
    /// [`hub_room::ScopedSpaceState::unrecorded_losses`] sees its lane only
    /// once the lane's operations are in the fold. A channel where no
    /// subject holds a lane folds exactly its two scopes, once.
    pub(super) fn fetch_loss_state(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        revocations: Option<&BTreeSet<RoomOperationId>>,
        batch: &[SignedRoomScopedOperation],
    ) -> Result<(Vec<RoomScopeIdBody>, Arc<ScopedSpaceState>), ScopedRoomError> {
        let mut scopes = vec![
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ];
        let base = authoring::fetch_state_with(&self.app, room_id, &scopes, batch)?;
        let lanes = loss_lanes(self.app.store(), &base, channel_id, revocations)?;
        if lanes.is_empty() {
            return Ok((scopes, base));
        }
        scopes.extend(lanes);
        let state = authoring::fetch_state_with(&self.app, room_id, &scopes, batch)?;
        Ok((scopes, state))
    }
}

/// The writer lanes of `channel_id` this store holds whose chains a record
/// of a loss there may state, read from its registry of known scopes and
/// judged by `state`, the channel's Space and authority fold: with
/// `revocations`, each lane of a membership incarnation one of them takes
/// from the lane's account ([`hub_room::ScopedSpaceState::loss_incarnations`]);
/// with `None` -- every loss, which the fold does not list -- each lane
/// whose account no longer reads the channel under that lane's incarnation,
/// the subject of a loss of access. Never every lane of the channel unless
/// every one of them is such a subject's.
fn loss_lanes(
    store: &Store,
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
    revocations: Option<&BTreeSet<RoomOperationId>>,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    if revocations.is_some_and(BTreeSet::is_empty) {
        return Ok(Vec::new());
    }
    let known = store.room_scoped_known_scopes(state.room_id())?;
    let lanes = authoring::channel_writer_scopes_in(&known, channel_id)
        .filter(|lane| {
            let (Some(account_id), Some(incarnation)) =
                (lane.subject_account_id, lane.authority_grant_id)
            else {
                return false;
            };
            match revocations {
                Some(revocations) => revocations.iter().any(|revocation_id| {
                    state
                        .loss_incarnations(*revocation_id, account_id)
                        .contains(&incarnation)
                }),
                None => state.channel_lane_basis(channel_id, account_id) != Some(incarnation),
            }
        })
        .collect();
    Ok(lanes)
}

/// The membership incarnation a `kind` denial of `subject_account_id` by
/// `author_account_id` names -- the subject's current one for a kick or a
/// leave, none for a ban -- once every refusal the module doc lists for it
/// is ruled out, in the reducer's own order: who may deny whom, then the
/// author's bit and an Admin subject, then the subject's standing.
fn denial_incarnation(
    state: &ScopedSpaceState,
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
    state: &ScopedSpaceState,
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
    state: &ScopedSpaceState,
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
/// subject's chains in the channel's own authority scope among
/// `channel_operations` -- that scope's admitted operations -- and among the
/// operations of `batch` there, since a subject recording its own loss
/// follows its earlier records, then the subject's writer lane there of
/// every membership incarnation the loss takes from, as `state`, the Space
/// and channel fold with the batch, reads them (ADR 0055 plan slice S34b).
fn loss_cutoffs(
    store: &Store,
    state: &ScopedSpaceState,
    channel_operations: &[SignedRoomScopedOperation],
    batch: &[SignedRoomScopedOperation],
    channel_id: RoomChannelId,
    revocation_id: RoomOperationId,
    subject_account_id: AccountId,
) -> Result<RoomScopedChainCutoffs, ScopedRoomError> {
    let room_id = state.room_id();
    let channel = authoring::channel_scope(room_id, channel_id);
    let batched = batch
        .iter()
        .filter(|operation| operation.unsigned.id_body.scope == channel);
    let mut heads = ChainHeads::new();
    record_chain_heads(
        &mut heads,
        channel_operations.iter().chain(batched),
        subject_account_id,
        None,
    );
    // Only the lanes this loss takes from: an earlier incarnation's lane
    // stays under the cutoff of the denial that ended it.
    for membership in state.loss_incarnations(revocation_id, subject_account_id) {
        let lane = authoring::writer_scope(room_id, channel_id, subject_account_id, membership);
        record_chain_heads(
            &mut heads,
            &authoring::fetch_scope_operations(store, lane)?,
            subject_account_id,
            Some(membership),
        );
    }
    chain_cutoffs(heads)
}

/// Records in `heads` the highest `author_seq` of every chain
/// `subject_account_id` authored among `operations` -- one scope's admitted
/// operations, and any of the same batch in it -- filed under
/// `writer_membership_operation_id`: `None` for the enclosing scope's own
/// chains, a lane's membership incarnation for a writer lane.
fn record_chain_heads<'a>(
    heads: &mut ChainHeads,
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
    subject_account_id: AccountId,
    writer_membership_operation_id: Option<RoomOperationId>,
) {
    for operation in operations {
        let body = &operation.unsigned.id_body;
        if body.author_account_id != subject_account_id {
            continue;
        }
        let head = heads
            .entry((
                writer_membership_operation_id,
                body.author_device_id,
                body.author_device_generation,
            ))
            .or_insert(0);
        *head = (*head).max(body.author_seq);
    }
}

/// `heads` as a cutoff list, strictly ascending by chain. A list that would
/// exceed [`hub_core::limits::ROOM_SCOPED_CHAIN_CUTOFFS`] fails as
/// [`ScopedRoomError::Limit`] rather than dropping a chain, which would cut
/// it at 0.
fn chain_cutoffs(heads: ChainHeads) -> Result<RoomScopedChainCutoffs, ScopedRoomError> {
    Ok(BoundedVec::new(
        heads
            .into_iter()
            .map(
                |((writer_membership_operation_id, device_id, device_generation), author_seq)| {
                    RoomScopedChainCutoff {
                        writer_membership_operation_id,
                        device_id,
                        device_generation,
                        author_seq,
                    }
                },
            )
            .collect(),
    )?)
}

/// Builds and signs one `GOVERNANCE` operation carrying `control` as
/// `author`'s `device`'s next step in `scope` -- the Space's governance
/// scope or a channel's authority scope, whose operation carries that
/// channel's proof too -- the shape every authoring method in [`super`]
/// builds inline for its own single operation. `batch` holds the
/// uncommitted operations of the same batch authored before it, in
/// dependency order: the operation comes right after this device's last one
/// of them in `scope`, or else after its last committed one there, naming
/// the scope's other current heads as causal parents
/// ([`authoring::next_step_after`]).
pub(super) fn sign_next_governance(
    store: &Store,
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let account_id = author.account_id();
    let (author_seq, previous, causal_parents) =
        authoring::next_step_after(store, scope, account_id, device, batch)?;
    let authority = match scope.channel_id {
        Some(channel_id) => authoring::channel_grant_authority(scope.room_id, channel_id)?,
        None => authoring::space_authority(scope.room_id)?,
    };
    let id_body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: account_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: author.current_manifest().manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(encode_canonical_body(control)?)?,
    };
    let operation_id = derive_room_scoped_operation_id(&id_body)?;
    Ok(
        device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?,
    )
}
