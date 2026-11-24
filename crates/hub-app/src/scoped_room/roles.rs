//! Roles and the system Admin class (ADR 0055 plan slice S33b, owner
//! decision 30): the app half of plan slice S33a's Space roles, and of plan
//! slice S38's ownership transfer.
//!
//! [`ScopedRoomUseCases::define_role`], [`ScopedRoomUseCases::update_role`]
//! and [`ScopedRoomUseCases::delete_role`] each author one Space-scope role
//! write; [`ScopedRoomUseCases::assign_role`] assigns a role to its subject's
//! current membership incarnation, with which the assignment ends, and
//! [`ScopedRoomUseCases::appoint_admin`] appoints an Admin the same way.
//! [`ScopedRoomUseCases::unassign_role`] and
//! [`ScopedRoomUseCases::remove_admin`] author, in one atomic batch, one
//! removal naming each assignment or appointment of the subject in force here
//! ([`GovernanceState::role_assignments`],
//! [`GovernanceState::admin_appointments`]), each chained right after the
//! one before it in this device's Space-scope chain. One removal already
//! ends every grant of its role and subject that does not follow it, but it
//! has no effect when the grant it names turns out to have none -- another
//! device's concurrent removal can see to that -- so naming each one keeps
//! the removal standing whichever of them loses its effect.
//!
//! An unassignment, an Admin removal, a role deletion and an update that
//! drops a bit of the role's mask each take something from their subjects,
//! and a channel learns of that loss only through a record there (ADR 0055
//! plan slice S34a, owner decision 33): each is committed as a loss batch
//! (`super::denial`'s "Loss batches") carrying, in every channel this device
//! can see, a record of it for each subject holding a chain there, so what a
//! demoted moderator did in the channel before stays and what it did after,
//! not having seen the revocation, loses the bits it took. A role loss that
//! takes only bits no channel judges -- kick, ban, unban, invite, role and
//! Space management, voice -- from a role no access grant names reaches no
//! channel, so its batch is the revocation alone (P-SPACE-AUTHZ slice AZ1,
//! `hub_room::GovernanceState::unrecorded_losses_among`). A batch past
//! `super::denial::MAX_LOSS_BATCH_OPERATIONS` is refused before anything is
//! committed ([`ScopedRoomError::LossBatchTooLarge`]). A loss batch by a
//! `manage_channels` holder rotates, in the same batch, every channel it
//! leaves exposed only when the line's current epoch is older than ten
//! minutes (`super::denial`); a later loss inside that window, and one by
//! anyone else, waits for the send path or the sweep: one a role grant gave
//! the subject, and, for an Admin removal, every private channel the former
//! Admin no longer reads.
//!
//! An assignment or an appointment gives its subject channels too (ADR 0055
//! plan slice S34d, owner decision 32), so its batch carries the keys: an
//! assignment seals the current epoch of every channel this device reads
//! that the assigned role's grant opens to the subject -- every retained
//! epoch when that grant gives the whole history (plan slice S35) -- and an
//! appointment seals every admitted epoch of every channel the owner reads
//! -- the whole retained history an Admin reads -- to the new Admin's
//! current devices. A
//! channel the author does not read waits for a device that does, whose
//! sweep seals it (`super::sweep`). Once one gives its subject a private
//! channel it could not read, the author's session runtime introduces itself
//! to the subject, so it hears of the channel at once (ADR 0055 plan slice
//! S34f, `super::session_runtime::ScopedIntroductions`).
//!
//! A role write, an assignment or an appointment changes permissions, so
//! every batch here wakes the Space's own queries -- its member list and
//! moderation -- and the Space list, whose summary carries the local
//! account's own permission mask (ADR 0055 plan slice S18); a loss batch
//! also wakes each channel it records the loss in.
//!
//! # Ownership handover
//!
//! ADR 0063: [`ScopedRoomUseCases::offer_ownership`] offers the Space to
//! another current member: one `OWNERSHIP_OFFERED` naming the heir's
//! current membership incarnation, its header naming the author's own
//! ownership record first, signed by the account root (the password
//! ceremony) at its place on the device chain
//! (`super::governance::sign_title_record`). An heir that is no Admin is
//! appointed one first, which seals it every channel key an Admin reads, so
//! it reads every channel's history before it owns the Space; the owner's
//! own open offers are closed in the offer's batch. Nothing moves until
//! [`ScopedRoomUseCases::accept_ownership`]: the heir's root-signed
//! `OWNERSHIP_ACCEPTED`, the old owner's loss, committed as a loss batch
//! (`super::denial`'s "Loss batches"); the old owner's sweep records it in
//! every channel it holds a chain in, so what it did there before stays the
//! owner's and what it did after, not having seen it, stands as a member's.
//! [`ScopedRoomUseCases::close_ownership_offer`] withdraws, declines or, in
//! a dispute, steps back; it is root-signed too. Each wakes the Space list,
//! the Space and every channel, since the owner reads each.
//!
//! # Refusals
//!
//! Every refusal is decided from local state before anything is signed, in
//! the reducer's own order, as a typed [`ScopedRoomError`]: a device whose
//! own account is no longer a member ([`ScopedRoomError::NotSpaceMember`],
//! through [`authoring::require_space_member`]); a role that does not stand
//! here ([`ScopedRoomError::RoleNotFound`]); a subject that is not a current
//! member ([`ScopedRoomError::NotSpaceMember`] naming it); and
//! [`ScopedRoomError::Rejected`] with the reducer's own reason for an author
//! without `manage_roles` (`RolePermissionDenied`), an Admin appointed or
//! removed by anyone but the owner (`AdminPermissionDenied`), a role or an
//! assignment carrying a bit its author does not hold
//! (`RoleGrantExceedsAuthor`), or a role assignment changed above the author's
//! class: only the owner changes the owner's roles, and only the owner or an
//! Admin changes an Admin's roles (`PrivilegedSubject`). Self-assignment and
//! a held role's update are allowed within the author's current bits. What the
//! reducer would admit but that would change nothing is refused too:
//! [`ScopedRoomError::RoleAlreadyAssigned`],
//! [`ScopedRoomError::RoleNotAssigned`], [`ScopedRoomError::AlreadyAdmin`]
//! and [`ScopedRoomError::NotAdmin`]. An offer is refused, with the
//! reducer's own reason, to anyone but the owner
//! (`OwnershipOfferNotOwner`) and to the owner itself
//! (`InvalidOwnershipOfferContext`), and as
//! [`ScopedRoomError::NotSpaceMember`] naming an heir that is no current
//! member; an acceptance of no offer open to the local account as
//! `OwnershipOfferClosed`. Each authored operation is then judged
//! by the room's governance, which already holds the ones its batch authored
//! before it (`super::governance::sign`), and one without effect is refused
//! as [`ScopedRoomError::Rejected`] with the reason it would lose, so nothing
//! without effect is ever committed.

use super::index::PermissionTarget;
use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError},
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_channel::RoomChannelName,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomAdminAppointedAction, RoomAdminRemovedAction, RoomIconId, RoomOwnershipAcceptedAction,
        RoomOwnershipOfferClosedAction, RoomOwnershipOfferedAction, RoomRoleAssignedAction,
        RoomRoleColor, RoomRoleDefinedAction, RoomRoleDeletedAction, RoomRoleUnassignedAction,
        RoomRoleUpdatedAction, RoomScopedControlAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};
use hub_room::{
    AcceptedRoomAccountAuthority, GovernanceState, GovernanceView, ScopedRejectReason,
    ScopedSpaceRole,
};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, epoch_rotation, governance, projection,
};
use crate::StateInvalidationScope;

/// A role's look beside its name (test round 1, T10): the colour and the
/// badge its holders' names show, each `None` for the default, and whether
/// the member list shows its holders as a group of their own. A definition
/// and an update each state it in full, so an update's `None` clears.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedRoleLook {
    pub color: Option<RoomRoleColor>,
    pub badge: Option<RoomIconId>,
    pub hoist: bool,
}

impl ScopedRoomUseCases {
    /// Replaces the Space's Everyone mask. A reduction signs its bounded
    /// frontier (ADR 0066); a grant authors exactly one governance record.
    pub fn set_everyone_permissions(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        permissions: RoomPermissions,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let mut cut_root = None;
        loop {
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let (author, state) = self.role_author_state(room_id)?;
            require_grantable(&state, author.account_id(), permissions)?;
            let reduces = !permissions.contains(state.everyone_permissions().standing);
            if reduces && cut_root.is_none() {
                drop(_guard);
                cut_root = Some(self.prepare_automatic_cut(room_id)?);
                continue;
            }
            let action =
                hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
                    version: WireVersion::new(),
                    permissions,
                    ext: Default::default(),
                };
            let control = RoomScopedControlAction::space_everyone_permissions_set(&action)?;
            return if reduces {
                self.author_role_revocation(
                    device,
                    author,
                    &state,
                    &control.automatically_cut(cut_root.expect("a captured reduction")),
                    now_ms,
                )
            } else {
                self.author_role_operation(device, author, &control, now_ms)
            };
        }
    }

    /// Replaces one channel override under its own authority scope and subject clock.
    ///
    /// ADR 0061: a channel that does not yet keep its own overrides first
    /// gets a sync record saying it does, and, while it follows a category,
    /// a copy of each of the category's overrides (and an empty override for
    /// each stale target of its own), so editing one target changes nothing
    /// else, as in Discord. That batch is committed as a loss batch.
    #[allow(clippy::too_many_arguments)]
    pub fn set_channel_permission_override(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        allow: RoomPermissions,
        deny: RoomPermissions,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        use hub_core::room_permission_controls::{
            RoomChannelPermissionOverrideSetAction, RoomPermissionOverrideTarget as Target,
        };
        let mut cut_root = None;
        loop {
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let (author, state) = self.role_author_state(room_id)?;
            let account_id = author.account_id();
            super::channel_settings::require_live_channel(&state, channel_id)?;
            if state.channel_lane_basis(channel_id, account_id).is_none() {
                return Err(ScopedRoomError::NoChannelAccess {
                    room_id,
                    channel_id,
                    account_id,
                });
            }
            require_grantable(&state, account_id, RoomPermissions::NONE)?;
            if !state
                .channel_permissions(account_id, channel_id)
                .is_some_and(|held| held.contains(allow.union(deny)))
            {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::RoleGrantExceedsAuthor,
                ));
            }
            if let Target::Role { role_id } = target {
                standing_role(&state, room_id, role_id)?;
            }
            let previous = state.channel_permission_override(channel_id, target);
            let reduces = previous.map_or(deny != RoomPermissions::NONE, |layer| {
                !allow.contains(layer.allow) || !layer.deny.contains(deny)
            });
            if reduces && cut_root.is_none() {
                drop(_guard);
                cut_root = Some(self.prepare_automatic_cut(room_id)?);
                continue;
            }
            let scope = authoring::channel_scope(room_id, channel_id);
            // ADR 0061: a channel following a category first keeps a copy of
            // what applies as its own; one keeping its own is edited in place.
            let detach = state.channel_permission_source(channel_id).is_some();
            let mut batch = if detach {
                self.detach_batch(device, &author, &state, channel_id, Some(target), now_ms)?
            } else {
                Vec::new()
            };
            let action = RoomChannelPermissionOverrideSetAction {
                version: WireVersion::new(),
                target,
                allow,
                deny,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::channel_permission_override_set(&action)?;
            let control = if reduces {
                control.automatically_cut(cut_root.expect("a captured reduction"))
            } else {
                control
            };
            let operation =
                governance::sign(&self.app, device, scope, &author, &control, &batch, now_ms)?;
            let operation_id = operation.unsigned.operation_id;
            batch.push(operation);
            let mut invalidations = role_invalidations(room_id);
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            });
            if reduces || detach {
                let rotate = manages_channels(&state, account_id);
                self.author_loss_batch(device, author, batch, rotate, invalidations, now_ms)?;
            } else {
                let mut authorities = BTreeMap::new();
                authorities.insert((room_id, account_id), author);
                self.commit_operations(room_id, batch, Vec::new(), &authorities, invalidations)?;
            }
            return Ok(operation_id);
        }
    }

    /// ADR 0061: the batch that makes a channel following a category keep
    /// its own overrides without changing what applies: a copy of every
    /// override that applies, and an empty one for each stale own target,
    /// `skip` aside, then a sync record naming no category.
    fn detach_batch(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        skip: Option<hub_core::room_permission_controls::RoomPermissionOverrideTarget>,
        now_ms: u64,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        use hub_core::room_permission_controls::{
            RoomChannelPermissionOverrideSetAction, RoomChannelPermissionSyncSetAction,
            RoomPermissionOverrideTarget as Target,
        };
        let scope = authoring::channel_scope(state.room_id(), channel_id);
        let mut batch: Vec<SignedRoomScopedOperation> = Vec::new();
        let applying: BTreeMap<Target, (RoomPermissions, RoomPermissions)> = state
            .permission_overrides(channel_id)
            .map(|(target, allow, deny)| (target, (allow, deny)))
            .collect();
        let mut targets: Vec<Target> = applying.keys().copied().collect();
        targets.extend(
            state
                .own_permission_overrides(channel_id)
                .map(|(target, _, _)| target)
                .filter(|target| !applying.contains_key(target)),
        );
        for copied in targets {
            if Some(copied) == skip {
                continue;
            }
            let (allow, deny) = applying
                .get(&copied)
                .copied()
                .unwrap_or((RoomPermissions::NONE, RoomPermissions::NONE));
            let action = RoomChannelPermissionOverrideSetAction {
                version: WireVersion::new(),
                target: copied,
                allow,
                deny,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::channel_permission_override_set(&action)?;
            batch.push(governance::sign(
                &self.app, device, scope, author, &control, &batch, now_ms,
            )?);
        }
        // The copies come first, while the channel still follows its
        // category: each equals what applies, so it adds nothing its author
        // must hold. The sync after them switches to an identical layer.
        let keep = RoomChannelPermissionSyncSetAction {
            version: WireVersion::new(),
            category_id: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_permission_sync_set(&keep)?;
        batch.push(governance::sign(
            &self.app, device, scope, author, &control, &batch, now_ms,
        )?);
        Ok(batch)
    }

    /// ADR 0061: makes a channel that follows a category (an archived one
    /// too) keep its own overrides, with what applies now copied, so nothing
    /// changes for its members. Needs `manage_roles` and every bit copied.
    pub fn keep_own_channel_permissions(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let (author, state) = self.role_author_state(room_id)?;
        let account_id = author.account_id();
        super::channel_settings::require_live_channel(&state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        require_grantable(&state, account_id, RoomPermissions::NONE)?;
        if state.channel_permission_source(channel_id).is_none() {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::UnknownCategory,
            ));
        }
        let batch = self.detach_batch(device, &author, &state, channel_id, None, now_ms)?;
        let operation_id = batch
            .last()
            .map(|sync| sync.unsigned.operation_id)
            .expect("a detach batch ends with its sync");
        let mut invalidations = role_invalidations(room_id);
        invalidations.push(StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        });
        self.author_loss_batch(device, author, batch, false, invalidations, now_ms)?;
        Ok(operation_id)
    }

    /// ADR 0061: replaces one target's override of `category_id`, which
    /// every channel synced with the category follows at once (one
    /// Space-scope record, never one per channel). Needs `manage_roles` and
    /// every permission named, Space-wide. One that takes a bit away is a
    /// statement-free loss, as a role update is.
    #[allow(clippy::too_many_arguments)]
    pub fn set_category_permission_override(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        category_id: hub_core::ids::RoomCategoryId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        allow: RoomPermissions,
        deny: RoomPermissions,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        use hub_core::room_permission_controls::{
            RoomCategoryPermissionOverrideSetAction, RoomPermissionOverrideTarget as Target,
        };
        let mut cut_root = None;
        loop {
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let (author, state) = self.role_author_state(room_id)?;
            super::channel_settings::require_live_space(&state)?;
            if state
                .category(category_id)
                .is_none_or(|category| category.archived)
            {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::UnknownCategory,
                ));
            }
            require_grantable(&state, author.account_id(), allow.union(deny))?;
            if let Target::Role { role_id } = target {
                standing_role(&state, room_id, role_id)?;
            }
            let previous = state
                .category_permission_overrides(category_id)
                .find(|(held, _, _)| *held == target);
            let reduces = previous.map_or(
                deny != RoomPermissions::NONE,
                |(_, held_allow, held_deny)| {
                    !allow.contains(held_allow) || !held_deny.contains(deny)
                },
            );
            if reduces && cut_root.is_none() {
                drop(_guard);
                cut_root = Some(self.prepare_automatic_cut(room_id)?);
                continue;
            }
            let action = RoomCategoryPermissionOverrideSetAction {
                version: WireVersion::new(),
                category_id,
                target,
                allow,
                deny,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::category_permission_override_set(&action)?;
            return if reduces {
                self.author_role_revocation(
                    device,
                    author,
                    &state,
                    &control.automatically_cut(cut_root.expect("a captured reduction")),
                    now_ms,
                )
            } else {
                self.author_role_operation(device, author, &control, now_ms)
            };
        }
    }

    /// ADR 0061: "sync with category": one record in the channel's own
    /// scope after which it follows its category's overrides and its own
    /// are set aside. Needs `manage_roles` and a channel in a live category.
    pub fn sync_channel_permissions(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        use hub_core::room_permission_controls::RoomChannelPermissionSyncSetAction;
        // ADR 0066: the sync is the moment the category's reductions begin
        // reaching this channel, so it commits the observed prefix then;
        // reusing the older category root would cut content written while
        // the channel still had its own permissive layer.
        let cut_root = self.prepare_automatic_cut(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let (author, state) = self.role_author_state(room_id)?;
        let account_id = author.account_id();
        super::channel_settings::require_live_channel(&state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        require_grantable(&state, account_id, RoomPermissions::NONE)?;
        // The live category the channel sits in: a sync names it, and from
        // then on a move changes nothing until the next sync.
        let Some(category) = state
            .channel_placement(channel_id)
            .and_then(|placement| placement.category_id)
            .filter(|category| {
                state
                    .category(*category)
                    .is_some_and(|category| !category.archived)
            })
        else {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::UnknownCategory,
            ));
        };
        let action = RoomChannelPermissionSyncSetAction {
            version: WireVersion::new(),
            category_id: Some(category),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_permission_sync_set(&action)?
            .automatically_cut(cut_root);
        let operation = governance::sign(
            &self.app,
            device,
            authoring::channel_scope(room_id, channel_id),
            &author,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = operation.unsigned.operation_id;
        let mut invalidations = role_invalidations(room_id);
        invalidations.push(StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        });
        // A sync can hand the channel's permissions to its category, which may
        // deny a bit its own layer allowed: commit it as a loss batch so a
        // manager's device records the loss and rotates when the line is old,
        // and a non-manager's change is swept by a manager's watcher.
        let rotate = manages_channels(&state, account_id);
        self.author_loss_batch(
            device,
            author,
            vec![operation],
            rotate,
            invalidations,
            now_ms,
        )?;
        Ok(operation_id)
    }

    /// Defines a role named `name` whose holders get `permissions`
    /// (`ROLE_DEFINED`), with `look`. Needs `manage_roles` and every bit of
    /// `permissions` -- see the module doc's refusals. Returns the role's
    /// id, its definition's own operation id, which every later operation on
    /// the role names.
    pub fn define_role(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        permissions: RoomPermissions,
        look: ScopedRoleLook,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        require_grantable(&state, author.account_id(), permissions)?;
        let action = RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new(name.to_owned())?,
            permissions,
            color: look.color,
            badge: look.badge,
            hoist: look.hoist,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_defined(&action)?;
        self.author_role_operation(device, author, &control, now_ms)
    }

    /// Replaces role `role_id`'s name, mask and look with `name`,
    /// `permissions` and `look` (`ROLE_UPDATED`); one dropping a bit of the
    /// mask signs its frontier (see the module doc). Needs `manage_roles` and
    /// every bit of `permissions`, including when the local account holds
    /// the role itself -- see the module doc's refusals. Returns the update's
    /// own operation id.
    #[allow(clippy::too_many_arguments)]
    pub fn update_role(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        role_id: RoomOperationId,
        name: &str,
        permissions: RoomPermissions,
        look: ScopedRoleLook,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let mut cut_root = None;
        loop {
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

            let (author, state) = self.role_author_state(room_id)?;
            let author_account_id = author.account_id();
            let role = standing_role(&state, room_id, role_id)?;
            if !permissions.contains(role.permissions) && cut_root.is_none() {
                drop(_guard);
                cut_root = Some(self.prepare_automatic_cut(room_id)?);
                continue;
            }
            require_grantable(&state, author_account_id, permissions)?;
            let action = RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id,
                name: RoomChannelName::new(name.to_owned())?,
                permissions,
                color: look.color,
                badge: look.badge,
                hoist: look.hoist,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::role_updated(&action)?;
            let control = match cut_root {
                Some(root) => control.automatically_cut(root),
                None => control,
            };
            return if permissions.contains(role.permissions) {
                self.author_role_operation(device, author, &control, now_ms)
            } else {
                self.author_role_revocation(device, author, &state, &control, now_ms)
            };
        }
    }

    /// Deletes role `role_id` (`ROLE_DELETED`), ending every assignment of
    /// it, committed with its channel records (see the module doc); a
    /// deletion is terminal. Needs `manage_roles`. Returns the deletion's
    /// own operation id.
    pub fn delete_role(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        role_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let cut_root = self.prepare_automatic_cut(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        standing_role(&state, room_id, role_id)?;
        require_grantable(&state, author.account_id(), RoomPermissions::NONE)?;
        let action = RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_deleted(&action)?.automatically_cut(cut_root);
        self.author_role_revocation(device, author, &state, &control, now_ms)
    }

    /// Assigns role `role_id` to `subject_account_id` (`ROLE_ASSIGNED`),
    /// naming the subject's current membership incarnation, with which the
    /// assignment ends: a rejoin needs a new one. Needs `manage_roles` and
    /// every bit of the role's mask. Only the owner changes the owner's roles;
    /// the owner or an Admin changes an Admin's. The subject must not hold
    /// the role already
    /// -- see the module doc's refusals. Committed with the current epoch
    /// key of every channel this device reads that the role opens to the
    /// subject (see the module doc). Returns the assignment's own operation
    /// id.
    pub fn assign_role(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        role_id: RoomOperationId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        let role = standing_role(&state, room_id, role_id)?;
        let membership = current_membership(&state, room_id, subject_account_id)?;
        require_grantable(&state, author.account_id(), role.permissions)?;
        require_role_subject(&state, author.account_id(), subject_account_id)?;
        if state.member_roles(subject_account_id).contains(&role_id) {
            return Err(ScopedRoomError::RoleAlreadyAssigned {
                room_id,
                account_id: subject_account_id,
            });
        }
        let action = RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id,
            subject_account_id,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_assigned(&action)?;
        let keys = GrantedKeys::GainedChannels;
        let assigned = self.author_role_grant(
            device,
            author,
            &state,
            &control,
            subject_account_id,
            keys,
            now_ms,
        )?;
        // A newly promoted role holder is an @role wake target at once, not only after the
        // next waker restart or registration change.
        self.app
            .sibling_wake
            .space_wake_registration_rebuild(room_id);
        Ok(assigned)
    }

    /// Takes role `role_id` from `subject_account_id`: one `ROLE_UNASSIGNED`
    /// naming each of the subject's assignments of the role in force here,
    /// in one batch with their channel records (see the module doc). Needs
    /// `manage_roles`, with the same subject hierarchy as assignment;
    /// refused with [`ScopedRoomError::RoleNotAssigned`] when the subject
    /// holds the role through no assignment. Returns the unassignments' own
    /// operation ids, in the order they were authored.
    pub fn unassign_role(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        role_id: RoomOperationId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let cut_root = self.prepare_automatic_cut(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        let author_account_id = author.account_id();
        standing_role(&state, room_id, role_id)?;
        current_membership(&state, room_id, subject_account_id)?;
        require_grantable(&state, author_account_id, RoomPermissions::NONE)?;
        require_role_subject(&state, author_account_id, subject_account_id)?;
        let assignments = state.role_assignments(subject_account_id, role_id);
        if assignments.is_empty() {
            return Err(ScopedRoomError::RoleNotAssigned {
                room_id,
                account_id: subject_account_id,
            });
        }
        let mut controls = Vec::with_capacity(assignments.len());
        for assignment_operation_id in assignments {
            let action = RoomRoleUnassignedAction {
                version: WireVersion::new(),
                assignment_operation_id,
                ext: Default::default(),
            };
            controls.push(
                RoomScopedControlAction::role_unassigned(&action)?.automatically_cut(cut_root),
            );
        }
        let rotate = manages_channels(&state, author_account_id);
        let removed = self.author_role_removals(device, author, &controls, rotate, now_ms)?;
        // The demoted holder must stop being a cached @role target on this waker too.
        self.app
            .sibling_wake
            .space_wake_registration_rebuild(room_id);
        Ok(removed)
    }

    /// Appoints `subject_account_id` a system Admin (`ADMIN_APPOINTED`),
    /// naming its current membership incarnation, with which the
    /// appointment ends. Owner-only; the owner is a class of its own and is
    /// never appointed, and an Admin is refused as
    /// [`ScopedRoomError::AlreadyAdmin`]. Committed with every admitted epoch
    /// key of every channel the owner reads, sealed to the new Admin (see
    /// the module doc). Returns the appointment's own operation id.
    pub fn appoint_admin(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        require_owner(
            &state,
            author.account_id(),
            ScopedRejectReason::AdminPermissionDenied,
        )?;
        let membership = current_membership(&state, room_id, subject_account_id)?;
        if state.owner_account_id() == Some(subject_account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PrivilegedSubject,
            ));
        }
        if state.is_admin(subject_account_id) {
            return Err(ScopedRoomError::AlreadyAdmin {
                room_id,
                account_id: subject_account_id,
            });
        }
        let action = RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::admin_appointed(&action)?;
        let keys = GrantedKeys::RetainedHistory;
        self.author_role_grant(
            device,
            author,
            &state,
            &control,
            subject_account_id,
            keys,
            now_ms,
        )
    }

    /// Ends `subject_account_id`'s Admin standing: one `ADMIN_REMOVED`
    /// naming each of its appointments in force here, in one batch with
    /// their channel records and the rotation of every private channel the
    /// former Admin no longer reads (see the module doc). Owner-only;
    /// refused with [`ScopedRoomError::NotAdmin`] when the subject is no
    /// Admin. Returns the removals' own operation ids, in the order they were
    /// authored.
    pub fn remove_admin(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let cut_root = self.prepare_automatic_cut(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        require_owner(
            &state,
            author.account_id(),
            ScopedRejectReason::AdminPermissionDenied,
        )?;
        current_membership(&state, room_id, subject_account_id)?;
        let appointments = state.admin_appointments(subject_account_id);
        if appointments.is_empty() {
            return Err(ScopedRoomError::NotAdmin {
                room_id,
                account_id: subject_account_id,
            });
        }
        let mut controls = Vec::with_capacity(appointments.len());
        for appointment_operation_id in appointments {
            let action = RoomAdminRemovedAction {
                version: WireVersion::new(),
                appointment_operation_id,
                ext: Default::default(),
            };
            controls
                .push(RoomScopedControlAction::admin_removed(&action)?.automatically_cut(cut_root));
        }
        let rotate = manages_channels(&state, author.account_id());
        self.author_role_removals(device, author, &controls, rotate, now_ms)
    }

    /// Offers the Space to `heir_account_id` (ADR 0063), a current member
    /// other than the owner, naming its current membership incarnation.
    /// `root`, the account's root key (the password ceremony a device
    /// removal uses), signs the offer. An heir that is no Admin is appointed
    /// one first, with the channel keys an Admin reads sealed to it, so it
    /// reads every channel's history before it owns the Space; a declined or
    /// withdrawn heir stays an ordinary Admin the owner can remove. The
    /// owner's own open offers are closed in the offer's batch: one offer is
    /// open at a time. Owner-only. Nothing moves until the heir accepts.
    /// Returns the offer's own operation id.
    pub fn offer_ownership(
        &self,
        device: &DeviceKeyBundle,
        root: &RootSigningKey,
        room_id: RoomId,
        heir_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let refusal = |state: &GovernanceState, author_account_id: AccountId| {
            require_owner(
                state,
                author_account_id,
                ScopedRejectReason::OwnershipOfferNotOwner,
            )?;
            if heir_account_id == author_account_id {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::InvalidOwnershipOfferContext,
                ));
            }
            current_membership(state, room_id, heir_account_id)
        };
        // One lock and one batch: every refusal and signature -- the heir's
        // appointment and its keys, the closes and the offer -- happens
        // before anything commits, so a refused offer appoints nobody.
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let (author, state) = self.role_author_state(room_id)?;
        let author_account_id = author.account_id();
        let membership = refusal(&state, author_account_id)?;
        let mut batch: Vec<SignedRoomScopedOperation> = Vec::new();
        let mut introduce = false;
        if !state.is_admin(heir_account_id) {
            let action = RoomAdminAppointedAction {
                version: WireVersion::new(),
                subject_account_id: heir_account_id,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::admin_appointed(&action)?;
            let (operations, opens) = self.role_grant_operations(
                device,
                &author,
                &state,
                &control,
                heir_account_id,
                GrantedKeys::RetainedHistory,
                now_ms,
            )?;
            batch = operations;
            introduce = opens;
        }
        for open in state.ownership_offers() {
            if open.offering_account_id != author_account_id {
                continue;
            }
            let close =
                RoomScopedControlAction::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
                    version: WireVersion::new(),
                    offer_operation_id: open.operation_id,
                    account_signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                })?;
            let signed = governance::sign_title_record(
                &self.app, device, root, &author, &close, &batch, now_ms,
            )?;
            batch.push(signed);
        }
        let action = RoomOwnershipOfferedAction {
            version: WireVersion::new(),
            new_owner_account_id: heir_account_id,
            new_owner_membership_operation_id: membership,
            account_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_offered(&action)?;
        let offer = governance::sign_title_record(
            &self.app, device, root, &author, &control, &batch, now_ms,
        )?;
        let operation_id = offer.unsigned.operation_id;
        batch.push(offer);
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author_account_id), author);
        self.commit_operations(
            room_id,
            batch,
            Vec::new(),
            &authorities,
            role_invalidations(room_id),
        )?;
        if introduce {
            self.app.scoped_room_runtime.introductions().request(
                author_account_id,
                room_id,
                vec![heir_account_id],
            );
        }
        Ok(operation_id)
    }

    /// Accepts the open offer `offer_operation_id` of the Space's ownership
    /// made to the local account (ADR 0063): the handover, signed by `root`,
    /// the account's root key. Refused with `OwnershipOfferClosed` when no
    /// such offer is open here. Once it commits the local account owns the
    /// Space, and the old owner records the loss in each channel. Returns
    /// the acceptance's own operation id.
    pub fn accept_ownership(
        &self,
        device: &DeviceKeyBundle,
        root: &RootSigningKey,
        room_id: RoomId,
        offer_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let (author, state) = self.role_author_state(room_id)?;
        let author_account_id = author.account_id();
        let open = state.ownership_offers().iter().any(|offer| {
            offer.operation_id == offer_operation_id && offer.heir_account_id == author_account_id
        });
        if !open {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::OwnershipOfferClosed,
            ));
        }
        let action = RoomOwnershipAcceptedAction {
            version: WireVersion::new(),
            offer_operation_id,
            account_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_accepted(&action)?.statement_free();
        let acceptance =
            governance::sign_title_record(&self.app, device, root, &author, &control, &[], now_ms)?;
        let operation_id = acceptance.unsigned.operation_id;
        let channel_ids = projection::known_channel_ids(&self.app, room_id)?;
        let mut invalidations = role_invalidations(room_id);
        invalidations.extend(channel_ids.iter().map(|channel_id| {
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: *channel_id,
            }
        }));
        self.author_loss_batch(
            device,
            author,
            vec![acceptance],
            false,
            invalidations,
            now_ms,
        )?;
        Ok(operation_id)
    }

    /// Closes the open offer `offer_operation_id` (ADR 0063): the offering
    /// account withdraws it, or the heir declines it -- or, in a disputed
    /// handover, the heir steps back. Needs no standing, as a leave needs
    /// none, but is account-signed like every title record: `root` is the
    /// local account's root key. Returns the close's own operation id.
    pub fn close_ownership_offer(
        &self,
        device: &DeviceKeyBundle,
        root: &RootSigningKey,
        room_id: RoomId,
        offer_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let author = self.local_account_authority(room_id)?;
        let control =
            RoomScopedControlAction::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
                version: WireVersion::new(),
                offer_operation_id,
                account_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })?;
        let close =
            governance::sign_title_record(&self.app, device, root, &author, &control, &[], now_ms)?;
        let operation_id = close.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        self.commit_operations(
            room_id,
            vec![close],
            Vec::new(),
            &authorities,
            role_invalidations(room_id),
        )?;
        Ok(operation_id)
    }

    /// The local account's authority for `room_id` and the room's
    /// governance, once the account is found to be a current member
    /// ([`authoring::require_space_member`]): where every use case here
    /// starts, under the room lock its caller holds.
    fn role_author_state(
        &self,
        room_id: RoomId,
    ) -> Result<(Arc<AcceptedRoomAccountAuthority>, Arc<GovernanceState>), ScopedRoomError> {
        self.settle_permissions_held(room_id, PermissionTarget::All)?;
        let author = self.local_account_authority(room_id)?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, author.account_id())?;
        Ok((author, state))
    }

    /// Signs `control` as `author`'s `device`'s next Space-scope operation
    /// ([`Self::sign_role_operation`]) and commits it. Returns its operation
    /// id.
    fn author_role_operation(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        control: &RoomScopedControlAction,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let operation = self.sign_role_operation(device, &author, control, now_ms)?;
        let operation_id = operation.unsigned.operation_id;
        let room_id = author.room_id();
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), author);
        self.commit_operations(
            room_id,
            vec![operation],
            Vec::new(),
            &authorities,
            role_invalidations(room_id),
        )?;
        Ok(operation_id)
    }

    /// [`Self::author_role_operation`] for an assignment or an Admin
    /// appointment of `subject_account_id`, committed in one batch with the
    /// channel keys it entitles the subject to (see the module doc): in every
    /// channel this device reads, the `KEYS_SEALED_V2` operations
    /// `keys` names, each channel's chained after this device's last
    /// operation there. `before` is the room's governance every refusal was
    /// decided from, without the grant. A channel whose keys this device
    /// cannot open is sealed nothing; the sweep of a device that can
    /// completes it. Returns the grant's own operation id.
    #[allow(clippy::too_many_arguments)]
    fn author_role_grant(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        before: &GovernanceState,
        control: &RoomScopedControlAction,
        subject_account_id: AccountId,
        keys: GrantedKeys,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let (operations, introduce) = self.role_grant_operations(
            device,
            &author,
            before,
            control,
            subject_account_id,
            keys,
            now_ms,
        )?;
        let operation_id = operations[0].unsigned.operation_id;
        let room_id = author.room_id();
        let author_account_id = author.account_id();
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author_account_id), author);
        // A key sealed to a member shows nowhere by itself; the grant's own
        // invalidations cover what changes.
        self.commit_operations(
            room_id,
            operations,
            Vec::new(),
            &authorities,
            role_invalidations(room_id),
        )?;
        if introduce {
            self.app.scoped_room_runtime.introductions().request(
                author_account_id,
                room_id,
                vec![subject_account_id],
            );
        }
        Ok(operation_id)
    }

    /// [`Self::author_role_grant`]'s uncommitted batch: the signed grant and
    /// the channel keys it entitles the subject to, with whether it opens a
    /// private channel the subject could not read. The caller holds the room
    /// lock and commits it.
    #[allow(clippy::too_many_arguments)]
    fn role_grant_operations(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        before: &GovernanceState,
        control: &RoomScopedControlAction,
        subject_account_id: AccountId,
        keys: GrantedKeys,
        now_ms: u64,
    ) -> Result<(Vec<SignedRoomScopedOperation>, bool), ScopedRoomError> {
        let grant = self.sign_role_operation(device, author, control, now_ms)?;
        let room_id = author.room_id();
        let granted = governance::state(&self.app, room_id)?;
        let mut operations = vec![grant];
        let mut introduce = false;
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            introduce = introduce
                || gains_private_channel(before, &granted, subject_account_id, channel_id);
            let sealed = self.seal_granted_channel(
                device,
                author,
                before,
                &granted,
                &operations,
                subject_account_id,
                keys,
                channel_id,
                now_ms,
            )?;
            operations.extend(sealed);
        }
        Ok((operations, introduce))
    }

    /// The `KEYS_SEALED_V2` operations [`Self::author_role_grant`]
    /// authors in `channel_id` after `batch`, the uncommitted assignment or
    /// appointment of `subject_account_id` and the operations sealed with it
    /// so far, with `granted` the room's governance holding the assignment or
    /// appointment and `before` the one without: none unless both `author`
    /// and, with the grant, the subject read the channel; with
    /// [`GrantedKeys::RetainedHistory`] every admitted epoch the subject
    /// holds no key of ([`Self::seal_retained_epochs`]); with
    /// [`GrantedKeys::GainedChannels`], when the subject reads the channel
    /// only through the grant, every retained epoch it holds no key of once
    /// the role's grant there gives it the whole history (ADR 0055 plan slice
    /// S35), else the current epoch when it holds no key of it
    /// ([`epoch_rotation::unsealed_readers`]).
    #[allow(clippy::too_many_arguments)]
    fn seal_granted_channel(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        before: &GovernanceState,
        granted: &GovernanceState,
        batch: &[SignedRoomScopedOperation],
        subject_account_id: AccountId,
        keys: GrantedKeys,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        if granted
            .channel_lane_basis(channel_id, author.account_id())
            .is_none()
        {
            return Ok(Vec::new());
        }
        let Some(membership) = granted.channel_lane_basis(channel_id, subject_account_id) else {
            return Ok(Vec::new());
        };
        let recipients = [(subject_account_id, membership)];
        let grants = match keys {
            GrantedKeys::RetainedHistory => {
                self.seal_retained_epochs(device, author, granted, channel_id, &recipients)?
            }
            GrantedKeys::GainedChannels => {
                let gained = before
                    .channel_access(subject_account_id, channel_id)
                    .is_none();
                if !gained {
                    return Ok(Vec::new());
                }
                // ADR 0055 plan slice S35: a role grant giving the subject the
                // channel's whole history seals it every retained epoch.
                if epoch_rotation::reads_whole_history(granted, subject_account_id, channel_id) {
                    self.seal_retained_epochs(device, author, granted, channel_id, &recipients)?
                } else {
                    let Some(epoch) = granted.channel_key_epoch(channel_id) else {
                        return Ok(Vec::new());
                    };
                    // A role delta asks only about this affected account.
                    // No all-member holder query is added to the role path.
                    if !epoch_rotation::reader_needs_epoch_key(
                        &self.app,
                        granted,
                        channel_id,
                        epoch.epoch_id,
                        subject_account_id,
                    )? {
                        return Ok(Vec::new());
                    }
                    self.seal_current_epoch(device, author, granted, channel_id, &recipients)?
                }
            }
        };
        authoring::author_keys_sealed_operations(
            &self.app, device, author, granted, channel_id, batch, grants, now_ms,
        )
    }

    /// [`Self::author_role_operation`] for a role deletion or an update
    /// dropping a bit of the mask: committed as a loss batch with its channel
    /// records ([`Self::author_loss_batch`], see the module doc). Returns its
    /// operation id.
    fn author_role_revocation(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        state: &GovernanceState,
        control: &RoomScopedControlAction,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let revocation = self.sign_role_operation(device, &author, control, now_ms)?;
        let operation_id = revocation.unsigned.operation_id;
        let invalidations = role_invalidations(author.room_id());
        let rotate = manages_channels(state, author.account_id());
        self.author_loss_batch(
            device,
            author,
            vec![revocation],
            rotate,
            invalidations,
            now_ms,
        )?;
        Ok(operation_id)
    }

    /// Signs `control` as `author`'s `device`'s next Space-scope operation,
    /// refused unless the room's governance finds it effective
    /// (`super::governance::sign`).
    fn sign_role_operation(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        control: &RoomScopedControlAction,
        now_ms: u64,
    ) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
        let space = authoring::space_scope(author.room_id());
        governance::sign(&self.app, device, space, author, control, &[], now_ms)
    }

    /// Signs each of `controls` -- removals -- as `author`'s `device`'s next
    /// Space-scope operation after the one before it, each refused unless the
    /// room's governance, already holding those before it, finds it effective,
    /// and commits them as one loss
    /// batch with their channel records ([`Self::author_loss_batch`]). Returns
    /// their operation ids in order.
    fn author_role_removals(
        &self,
        device: &DeviceKeyBundle,
        author: Arc<AcceptedRoomAccountAuthority>,
        controls: &[RoomScopedControlAction],
        rotate: bool,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let room_id = author.room_id();
        let space = authoring::space_scope(room_id);
        let mut operations: Vec<SignedRoomScopedOperation> = Vec::with_capacity(controls.len());
        for control in controls {
            let operation = governance::sign(
                &self.app,
                device,
                space,
                &author,
                control,
                &operations,
                now_ms,
            )?;
            operations.push(operation);
        }
        let operation_ids = operations
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        let invalidations = role_invalidations(room_id);
        self.author_loss_batch(device, author, operations, rotate, invalidations, now_ms)?;
        Ok(operation_ids)
    }
}

/// Which channel keys an assignment's or appointment's batch seals to its
/// subject (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrantedKeys {
    /// The current epoch of each channel the grant opens to the subject: a
    /// role assignment.
    GainedChannels,
    /// Every admitted epoch of every channel: an Admin appointment, since an
    /// Admin reads each channel's whole retained history.
    RetainedHistory,
}

/// ADR 0055 plan slice S34f: whether `granted`, the room's governance with
/// the uncommitted assignment or appointment of `subject_account_id`, gives
/// it `channel_id`, a private channel it does not read in `before`, the one
/// without -- what makes [`ScopedRoomUseCases::author_role_grant`] ask this
/// device's session runtime to introduce itself to the subject (see the
/// module doc).
fn gains_private_channel(
    before: &GovernanceState,
    granted: &GovernanceState,
    subject_account_id: AccountId,
    channel_id: RoomChannelId,
) -> bool {
    before.is_private(channel_id)
        && before
            .channel_access(subject_account_id, channel_id)
            .is_none()
        && granted.is_private(channel_id)
        && granted
            .channel_access(subject_account_id, channel_id)
            .is_some()
}

/// Whether `account_id` holds `manage_channels` in `state`: a loss it
/// authors then rotates, in its own batch, every channel it reads that the
/// loss leaves exposed and whose line epoch is old enough (see the module doc).
fn manages_channels(state: &GovernanceState, account_id: AccountId) -> bool {
    state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS))
}

/// What a role, Admin or ownership change wakes (ADR 0055 plan slice S18):
/// it changes members' roles and permissions -- the role list
/// (`SpaceRoles`), the member list and moderation (`Space`) and the Space
/// list's summary of the local account's own (`SpaceList`). ADR 0063's
/// offers appear in the role read, so an offer opening or closing wakes it
/// here as well.
fn role_invalidations(room_id: RoomId) -> Vec<StateInvalidationScope> {
    vec![
        StateInvalidationScope::SpaceList,
        StateInvalidationScope::SpaceRoles { room_id },
        StateInvalidationScope::Space { room_id },
    ]
}

/// Role `role_id` as it stands in `state`, else
/// [`ScopedRoomError::RoleNotFound`]: never defined here, defined without
/// effect, or deleted.
fn standing_role(
    state: &GovernanceState,
    room_id: RoomId,
    role_id: RoomOperationId,
) -> Result<ScopedSpaceRole, ScopedRoomError> {
    state
        .role(role_id)
        .ok_or(ScopedRoomError::RoleNotFound { room_id, role_id })
}

/// `subject_account_id`'s current membership incarnation, what an assignment
/// or appointment names, else [`ScopedRoomError::NotSpaceMember`] naming the
/// subject.
fn current_membership(
    state: &GovernanceState,
    room_id: RoomId,
    subject_account_id: AccountId,
) -> Result<RoomOperationId, ScopedRoomError> {
    state
        .membership(subject_account_id)
        .ok_or(ScopedRoomError::NotSpaceMember {
            room_id,
            account_id: subject_account_id,
        })
}

/// Protects the Owner and Admin classes independently of permission masks.
fn require_role_subject(
    state: &GovernanceState,
    author_account_id: AccountId,
    subject_account_id: AccountId,
) -> Result<(), ScopedRoomError> {
    let owner = state.owner_account_id();
    let by_owner = owner == Some(author_account_id);
    let protected = owner == Some(subject_account_id) && !by_owner
        || state.is_admin(subject_account_id) && !by_owner && !state.is_admin(author_account_id);
    if protected {
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PrivilegedSubject,
        ))
    } else {
        Ok(())
    }
}

/// Refuses, with the reducer's own reason, an author without `manage_roles`
/// (`RolePermissionDenied`) and one that does not hold every bit of `bits`
/// (`RoleGrantExceedsAuthor`): an issuer puts into a role, and hands out a
/// role carrying, only bits it holds itself.
fn require_grantable(
    state: &GovernanceState,
    author_account_id: AccountId,
    bits: RoomPermissions,
) -> Result<(), ScopedRoomError> {
    let held = state
        .permission_of(author_account_id)
        .unwrap_or(RoomPermissions::NONE);
    if !held.contains(RoomPermissions::MANAGE_ROLES) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::RolePermissionDenied,
        ));
    }
    if !held.contains(bits) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::RoleGrantExceedsAuthor,
        ));
    }
    Ok(())
}

/// Refuses anyone but the Space's current owner -- the one its chain of
/// ownership ends with (ADR 0055 plan slice S38) -- with the reducer's own
/// `denied` reason: only the owner appoints or removes an Admin
/// (`AdminPermissionDenied`) or transfers the Space
/// (`OwnershipOfferNotOwner`).
fn require_owner(
    state: &GovernanceState,
    author_account_id: AccountId,
    denied: ScopedRejectReason,
) -> Result<(), ScopedRoomError> {
    if state.owner_account_id() == Some(author_account_id) {
        Ok(())
    } else {
        Err(ScopedRoomError::Rejected(denied))
    }
}
