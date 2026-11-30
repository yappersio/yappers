//! Channel and Space settings (ADR 0055 plan slice S41c, owner decisions
//! 69 to 72): renaming a channel and setting its topic and its icon (test
//! round 1, T10), deleting a channel, renaming the Space and deleting it.
//!
//! A channel's name, topic and icon are `CHANNEL_UPDATED` controls in its own
//! authority scope, so only its readers ever learn them, and its deletion is
//! a `CHANNEL_ARCHIVED` there; the Space's name and deletion are
//! `SPACE_UPDATED` and `SPACE_ARCHIVED` in the Space scope. Each use case
//! authors one governance operation as this device's next step in its scope
//! (`super::governance::sign`) and refuses, before anything is signed, what
//! the room's governance would refuse or what would change nothing: a
//! device whose account is no member ([`ScopedRoomError::NotSpaceMember`]),
//! a deleted Space ([`ScopedRoomError::SpaceArchived`]) or channel
//! ([`ScopedRoomError::ChannelArchived`]), a channel the local account does
//! not manage or read ([`ScopedRoomError::Rejected`],
//! [`ScopedRoomError::NoChannelAccess`]), and a name, topic or icon the
//! carrier's own shape rules refuse ([`ScopedRoomError::ControlShape`]). The Space's
//! rename needs `manage_space` and its deletion its owner, which the reducer
//! decides ([`ScopedRoomError::Rejected`]).
//!
//! # Deletion
//!
//! Deleting is terminal: nothing restores a deleted channel or Space. A
//! deleted channel leaves every list, read and search of this device
//! (`super::projection`, `super::search`), nobody takes part in its voice
//! any more, its content is never authored or served again -- sessions
//! serve only its authority scope, so the deletion itself still spreads
//! (`super::sync`) -- and no key of it is rotated or resealed
//! (`super::epoch_rotation`, `super::sweep`), since nothing is ever
//! encrypted there again. A deleted Space is all of that for every channel
//! at once; its members see it as deleted and remove it by leaving, which
//! authors nothing in its channels (`super::denial`), its owner's own copy
//! leaves the Space list, and it takes no invites or join requests. What was
//! written stays on disk, hidden, until a later purge: nothing here claims
//! it is erased.
//!
//! [`require_live_space`] and [`require_live_channel`] are the refusals
//! every other use case that writes to, or reads the content of, a channel
//! runs first.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    ids::{RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_scoped_control::{
        ChannelUpdatedExt, RoomChannelArchivedAction, RoomChannelType, RoomChannelUpdatedAction,
        RoomIconId, RoomScopedControlAction, RoomSpaceArchivedAction, RoomSpaceUpdatedAction,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedRejectReason};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, governance, projection, require_channel_manager,
};
use crate::StateInvalidationScope;

impl ScopedRoomUseCases {
    /// Renames `channel_id` and/or sets its topic and/or its icon
    /// (`CHANNEL_UPDATED`, ADR 0055 owner decision 70; the icon since test
    /// round 1, T10): `name`, `topic` and `icon` are each left as they are
    /// when `None`, an empty `topic` clears the topic and `Some(None)` clears
    /// the icon. At least one must be given. Needs `manage_channels` and
    /// access to the channel; see the module doc for every refusal. Returns
    /// the update's own operation id.
    #[allow(clippy::too_many_arguments)]
    pub fn update_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        name: Option<&str>,
        topic: Option<&str>,
        icon: Option<Option<&str>>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let icon = match icon {
            Some(Some(icon)) => Some(Some(RoomIconId::new(icon.to_owned())?)),
            Some(None) => Some(None),
            None => None,
        };
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: name
                .map(|name| RoomChannelName::new(name.to_owned()))
                .transpose()?,
            topic: topic
                .map(|topic| RoomChannelTopic::new(topic.to_owned()))
                .transpose()?,
            icon,
            ext: Default::default(),
        };
        action.validate_shape()?;
        let control = RoomScopedControlAction::channel_updated(&action)?;
        self.author_channel_setting(
            device,
            room_id,
            channel_id,
            &control,
            ScopedRejectReason::ChannelUpdatePermissionDenied,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
            now_ms,
        )
    }

    /// #214: sets (`Some`) or clears (`None`) the ordinary text channel that
    /// is `channel_id`'s own chat: a voice channel's call chat, or the chat
    /// beside an app channel's Yapp (cleared, the app channel has none: its
    /// members see the Yapp only). Refuses when the first is no live voice or
    /// app channel or the second no live text channel of this Space, then
    /// authors a `CHANNEL_UPDATED` carrying only `ext.chat`. Needs
    /// `manage_channels` and access to the channel. Returns the update's own
    /// operation id.
    pub fn set_channel_chat(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        chat: Option<RoomChannelId>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        require_live_space(&state)?;
        require_live_channel(&state, channel_id)?;
        if !matches!(
            state.channel_type(channel_id),
            Some(RoomChannelType::VOICE | RoomChannelType::APP)
        ) {
            return Err(ScopedRoomError::InvalidChannelChatTarget);
        }
        if let Some(chat) = chat {
            require_live_channel(&state, chat)?;
            if state.channel_type(chat) != Some(RoomChannelType::TEXT) {
                return Err(ScopedRoomError::InvalidChannelChatTarget);
            }
        }
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: None,
            topic: None,
            icon: None,
            ext: ChannelUpdatedExt {
                chat: Some(chat),
                ..ChannelUpdatedExt::default()
            },
        };
        action.validate_shape()?;
        let control = RoomScopedControlAction::channel_updated(&action)?;
        let mut invalidations = vec![
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ];
        if let Some(chat) = chat {
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: chat,
            });
        }
        self.author_channel_setting(
            device,
            room_id,
            channel_id,
            &control,
            ScopedRejectReason::ChannelUpdatePermissionDenied,
            invalidations,
            now_ms,
        )
    }

    /// Deletes `channel_id` for everyone (`CHANNEL_ARCHIVED`, ADR 0055
    /// owner decision 71): terminal, see the module doc's "Deletion". Needs
    /// `manage_channels` and access to the channel. Returns the deletion's
    /// own operation id.
    pub fn archive_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let action = RoomChannelArchivedAction {
            version: WireVersion::new(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_archived(&action)?;
        // The channel leaves the Space list's channel count, the channel
        // list and its own open view.
        let archived = self.author_channel_setting(
            device,
            room_id,
            channel_id,
            &control,
            ScopedRejectReason::ChannelArchivePermissionDenied,
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
            now_ms,
        )?;
        // Webxdc S6r2: a deleted app room is no longer pulled.
        self.app
            .store()
            .webxdc_state()
            .forget_app_rooms_opened(room_id, Some(channel_id))?;
        // A deleted channel keeps no key-bundle custody for its own line.
        self.app
            .store()
            .delete_room_scoped_key_bundles_of_line(room_id, channel_id)?;
        Ok(archived)
    }

    /// Renames the Space (`SPACE_UPDATED`, ADR 0055 owner decision 70).
    /// Needs `manage_space`, which the reducer decides; see the module doc
    /// for every other refusal. Returns the rename's own operation id.
    pub fn rename_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        // Only a group goes unnamed; a Space keeps a name.
        if name.is_empty() {
            return Err(
                hub_core::room_scoped_control::RoomScopedControlShapeError::InvalidDisplayName
                    .into(),
            );
        }
        let action = RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new(name.to_owned())?),
            description: None,
            ext: Default::default(),
        };
        action.validate_shape()?;
        let control = RoomScopedControlAction::space_updated(&action)?;
        self.author_space_setting(
            device,
            room_id,
            &control,
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
            now_ms,
        )
    }

    /// The Space's current GIPHY content rating (test round 1, GIFs, design
    /// slice D2), the `pg-13` default when no update carries one.
    pub fn giphy_rating(
        &self,
        room_id: RoomId,
    ) -> Result<hub_core::giphy::GiphyRating, ScopedRoomError> {
        Ok(governance::state(&self.app, room_id)?.giphy_rating())
    }

    /// Sets the Space's GIPHY content rating (test round 1, GIFs, design
    /// slice D2): one `SPACE_UPDATED` carrying only the even extension field
    /// 2, so a Space can change its rating without renaming itself. Needs
    /// `manage_space`, which the reducer decides. Returns the update's own
    /// operation id.
    pub fn set_giphy_rating(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        rating: hub_core::giphy::GiphyRating,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let action = RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: None,
            description: None,
            ext: hub_core::room_scoped_control::RoomSpaceUpdatedExt {
                giphy_rating: Some(rating),
                ..Default::default()
            },
        };
        action.validate_shape()?;
        let control = RoomScopedControlAction::space_updated(&action)?;
        self.author_space_setting(
            device,
            room_id,
            &control,
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
            now_ms,
        )
    }

    /// Deletes the Space for everyone (`SPACE_ARCHIVED`, ADR 0055 owner
    /// decision 72): only its owner may, which the reducer decides, and it
    /// is terminal -- see the module doc's "Deletion". Every channel this
    /// device knows is woken with it. Returns the deletion's own operation
    /// id.
    pub fn archive_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let action = RoomSpaceArchivedAction {
            version: WireVersion::new(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_archived(&action)?;
        let mut invalidations = vec![
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
        ];
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            });
        }
        self.author_space_setting(device, room_id, &control, invalidations, now_ms)
    }

    /// ADR 0066 section 7: the Space owner voids the loss
    /// `loss_operation_id` -- a kick, a ban, a role or Admin removal, a role
    /// or mask reduction, an access revocation -- which then takes nothing
    /// on any member, as if never signed; or a purge or a prune, whose content
    /// shows again (hostile audit GV-1; honest devices keep it for
    /// `purge::DELETION_GRACE_MS` first). Refused for anyone but the owner,
    /// and for a member's own leave or an ownership acceptance.
    pub fn void_loss(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        loss_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        if state.owner_account_id() != Some(self.local_account_id()?) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::LossVoidNotOwner,
            ));
        }
        // A prune, an access revocation and a channel override live in their channel's scope.
        let mut found = authoring::find_scope_operation(
            self.app.store(),
            authoring::space_scope(room_id),
            loss_operation_id,
        )?;
        let mut loss_channel = None;
        if found.is_none() {
            for channel_id in projection::known_channel_ids(&self.app, room_id)? {
                found = authoring::find_scope_operation(
                    self.app.store(),
                    authoring::channel_scope(room_id, channel_id),
                    loss_operation_id,
                )?;
                if found.is_some() {
                    loss_channel = Some(channel_id);
                    break;
                }
            }
        }
        let loss = found.and_then(|operation| {
            hub_core::room_scoped_control::decode_room_scoped_control_action(&operation).ok()
        });
        if !loss.is_some_and(|action| hub_room::is_voidable(&action)) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::LossNotVoidable,
            ));
        }
        let action = hub_core::room_scoped_control::RoomLossVoidedAction {
            version: WireVersion::new(),
            loss_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::loss_voided(&action)?;
        let mut invalidations = vec![
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
        ];
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            });
        }
        // Hostile audit GV-1: the void is signed in the loss's own scope.
        match loss_channel {
            Some(channel_id) => self.author_channel_setting(
                device,
                room_id,
                channel_id,
                &control,
                ScopedRejectReason::LossVoidNotOwner,
                invalidations,
                now_ms,
            ),
            None => self.author_space_setting(device, room_id, &control, invalidations, now_ms),
        }
    }

    /// The body of [`Self::update_channel`] and [`Self::archive_channel`]:
    /// under the room lock, refuses per the module doc, a deleted channel
    /// before a missing permission -- `denied` naming the reducer's own
    /// refusal for an account without `manage_channels` -- then signs
    /// `control` as this device's next step in the channel's authority scope
    /// and commits it, publishing `invalidations`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn author_channel_setting(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        control: &RoomScopedControlAction,
        denied: ScopedRejectReason,
        invalidations: Vec<StateInvalidationScope>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let channel = authoring::channel_scope(room_id, channel_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_live_channel(&state, channel_id)?;
        require_channel_manager(&state, room_id, channel_id, account_id, denied)?;

        let operation = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            control,
            &[],
            now_ms,
        )?;
        let operation_id = operation.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(room_id, operation, Vec::new(), &authorities, invalidations)?;
        Ok(operation_id)
    }

    /// The body of [`Self::rename_space`] and [`Self::archive_space`]:
    /// under the room lock, refuses a device whose account is no member and
    /// a deleted Space, then signs `control` as this device's next step in
    /// the Space scope, leaves its permission to the reducer and commits it,
    /// publishing `invalidations`.
    pub(super) fn author_space_setting(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        control: &RoomScopedControlAction,
        invalidations: Vec<StateInvalidationScope>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_live_space(&state)?;

        let operation = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            control,
            &[],
            now_ms,
        )?;
        let operation_id = operation.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(room_id, operation, Vec::new(), &authorities, invalidations)?;
        Ok(operation_id)
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: the chunk index whose signature a test fails, to prove the
    /// chunks commit together.
    pub(super) static DEVICE_PAST_SIGN_FAIL_AT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

impl ScopedRoomUseCases {
    /// [`Self::author_space_setting`] for every chunk of `removed`'s past
    /// (ADR 0062 N2), signed in order and committed in one batch: a failure
    /// leaves no chunk behind, so the memo can never hide a missing one.
    pub(super) fn author_device_past_fixes(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        controls: &[RoomScopedControlAction],
        removed: authoring::RemovedDevice,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_live_space(&state)?;
        let mut operations = Vec::with_capacity(controls.len());
        for (index, control) in controls.iter().enumerate() {
            #[cfg(not(test))]
            let _ = index;
            #[cfg(test)]
            if DEVICE_PAST_SIGN_FAIL_AT.with(std::cell::Cell::get) == Some(index) {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
            operations.push(governance::sign_device_past_fix(
                &self.app,
                device,
                authoring::space_scope(room_id),
                &local_authority,
                control,
                removed,
                &operations,
                now_ms,
            )?);
        }
        let operation_ids = operations
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations(
            room_id,
            operations,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        Ok(operation_ids)
    }
}

/// Refuses anything written to, or read from, a Space its owner deleted
/// (ADR 0055 owner decision 72): [`ScopedRoomError::SpaceArchived`] once
/// `state` holds its `SPACE_ARCHIVED`.
pub(super) fn require_live_space(state: &GovernanceState) -> Result<(), ScopedRoomError> {
    if state.is_archived() {
        return Err(ScopedRoomError::SpaceArchived {
            room_id: state.room_id(),
        });
    }
    Ok(())
}

/// [`require_live_space`], then [`ScopedRoomError::ChannelArchived`] once
/// `state` holds an effective `CHANNEL_ARCHIVED` of `channel_id` (ADR 0055
/// owner decision 71): the refusal every write to, and every read of the
/// content of, a deleted channel meets.
pub(super) fn require_live_channel(
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<(), ScopedRoomError> {
    require_live_space(state)?;
    if state.is_channel_archived(channel_id) {
        return Err(ScopedRoomError::ChannelArchived {
            room_id: state.room_id(),
            channel_id,
        });
    }
    Ok(())
}
