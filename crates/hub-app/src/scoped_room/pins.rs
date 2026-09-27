//! Pins (ADR 0055 plan slice S42c, owner decision 76): pinning and
//! unpinning a message and listing a channel's pinned messages.
//!
//! A channel's pins are an observed-remove set in its authority scope: a
//! `MESSAGE_PINNED` names a message create, and a `MESSAGE_UNPINNED` ends
//! one pin it saw. Both need `delete_others_messages` and access to the
//! channel, which the reducer decides ([`ScopedRoomError::Rejected`] with
//! `PinPermissionDenied`). Governance never resolves what a pin names, so
//! the read side does: a channel shows the pins whose messages this device
//! shows with their content -- in its reader's history, admitted with
//! effect (or `EpochUnknown`) and not deleted -- as each message's pinned
//! flag (`super::reactions`), its channel's pinned count
//! (`super::projection`) and [`ScopedRoomUseCases::pinned_messages`], the
//! newest [`MAX_SCOPED_PINNED_MESSAGES`] of them.
//!
//! ADR 0055 plan slice S46e: which messages resolve, show or are deleted
//! comes from the content index (design section 7, `super::index`), never a
//! content fold -- the live pin *set* itself stays governance
//! (`hub_room::ScopedSpaceState::live_pins`) until S46m, unaffected by this
//! slice.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_scoped_control::{
        RoomMessagePinnedAction, RoomMessageUnpinnedAction, RoomScopedControlAction,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedSpaceState;

use super::{
    ScopedMessageView, ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, delivery::ScopedDeliveryWatermarks, denial, index, require_admit,
};
use crate::StateInvalidationScope;

/// Bounds [`ScopedRoomUseCases::pinned_messages`]: the newest pins a channel
/// shows (ADR 0055 owner decision 76).
pub const MAX_SCOPED_PINNED_MESSAGES: usize = 50;

impl ScopedRoomUseCases {
    /// Pins the message `message_id` names in `channel_id`
    /// (`MESSAGE_PINNED`, ADR 0055 owner decision 76). Refused before
    /// anything is signed, as a typed [`ScopedRoomError`]: a device whose
    /// account is no member or does not read the channel, a deleted channel
    /// or Space, a message this device does not show
    /// ([`ScopedRoomError::MessageIdNotFound`]) or shows as deleted
    /// ([`ScopedRoomError::MessageAlreadyDeleted`]), one already pinned
    /// ([`ScopedRoomError::Rejected`] with `PinAlreadyLive`) and an account
    /// without `delete_others_messages`. Returns the pin's own operation id.
    pub fn pin_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let (target, deleted) = self.pin_target(room_id, channel_id, &state, message_id)?;
        if deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: target,
            });
        }

        let action = RoomMessagePinnedAction {
            version: WireVersion::new(),
            message_create_operation_id: target,
        };
        let control = RoomScopedControlAction::message_pinned(&action)?;
        let pin = denial::sign_next_governance(
            self.app.store(),
            device,
            channel,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let pin_operation_id = pin.unsigned.operation_id;
        require_admit(&state, &pin)?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(
            room_id,
            pin,
            Vec::new(),
            &authorities,
            pin_invalidations(room_id, channel_id),
        )?;
        Ok(pin_operation_id)
    }

    /// Unpins the message `message_id` names in `channel_id`: one
    /// `MESSAGE_UNPINNED` for every live pin of it, in one batch (ADR 0055
    /// owner decision 76), a deleted message's included. Refused like
    /// [`Self::pin_message`], and with [`ScopedRoomError::MessageNotPinned`]
    /// when no pin of it is live here. Returns the unpins' own operation
    /// ids, in the order they were authored.
    pub fn unpin_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let (target, _deleted) = self.pin_target(room_id, channel_id, &state, message_id)?;
        let pins: Vec<RoomOperationId> = state
            .live_pins(channel_id)
            .filter(|(_, pinned)| *pinned == target)
            .map(|(pin_operation_id, _)| pin_operation_id)
            .collect();
        if pins.is_empty() {
            return Err(ScopedRoomError::MessageNotPinned {
                room_id,
                channel_id,
                message_id,
            });
        }

        let mut unpins = Vec::with_capacity(pins.len());
        for pin_operation_id in pins {
            let action = RoomMessageUnpinnedAction {
                version: WireVersion::new(),
                pin_operation_id,
            };
            let control = RoomScopedControlAction::message_unpinned(&action)?;
            let unpin = denial::sign_next_governance(
                self.app.store(),
                device,
                channel,
                &local_authority,
                &control,
                &unpins,
                now_ms,
            )?;
            let checked =
                authoring::fetch_state_with(&self.app, room_id, &[space, channel], &unpins)?;
            require_admit(&checked, &unpin)?;
            unpins.push(unpin);
        }
        let unpin_operation_ids = unpins
            .iter()
            .map(|unpin| unpin.unsigned.operation_id)
            .collect();

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations(
            room_id,
            unpins,
            Vec::new(),
            &authorities,
            pin_invalidations(room_id, channel_id),
        )?;
        Ok(unpin_operation_ids)
    }

    /// `channel_id`'s pinned messages, newest pin first: every message a
    /// live pin names that this device shows with its content (see the
    /// module doc), at most [`MAX_SCOPED_PINNED_MESSAGES`], each ordered by
    /// the latest live pin of it. Each view is exactly the one
    /// [`Self::messages`] shows, reactions included. Refused like
    /// [`Self::messages`].
    pub fn pinned_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Vec<ScopedMessageView>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }
        channel_settings::require_live_channel(&state, channel_id)?;
        let history = state.channel_history(local_account_id, channel_id).ok_or(
            ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            },
        )?;

        index::ensure_index_ready(&self.app, room_id)?;
        let store = self.app.store();
        let mut pins_by_target: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> =
            BTreeMap::new();
        for (pin_operation_id, target) in state.live_pins(channel_id) {
            pins_by_target
                .entry(target)
                .or_default()
                .insert(pin_operation_id);
        }
        let mut newest: Vec<((u64, RoomOperationId), index::ResolvedMessage)> = Vec::new();
        for (target, pin_operation_ids) in pins_by_target {
            let Some(message) = self.resolve_message(room_id, channel_id, target)? else {
                continue;
            };
            if message.deleted || message.current.is_none() {
                continue;
            }
            if !history.shows(message.create.unsigned.id_body.created_at_ms) {
                continue;
            }
            let mut latest = None;
            for pin_operation_id in pin_operation_ids {
                let pin = authoring::find_scope_operation(store, channel, pin_operation_id)?;
                let pinned_at_ms = pin.map_or(0, |pin| pin.unsigned.id_body.created_at_ms);
                latest = latest.max(Some((pinned_at_ms, pin_operation_id)));
            }
            if let Some(latest) = latest {
                newest.push((latest, message));
            }
        }
        newest.sort_by(|(a, _), (b, _)| b.cmp(a));
        newest.truncate(MAX_SCOPED_PINNED_MESSAGES);

        let deliveries = ScopedDeliveryWatermarks::load(
            store,
            local_account_id,
            newest.iter().map(|(_, message)| &message.create),
        )?;
        let mut views = Vec::with_capacity(newest.len());
        for (_, message) in &newest {
            let delivery = deliveries.delivery(&message.create);
            views.push(
                self.open_scoped_message_view(device, room_id, channel_id, message, delivery)?,
            );
        }
        self.mark_message_views(device, room_id, channel_id, &state, &mut views)?;
        Ok(views)
    }

    /// How many of `channel_id`'s live pins currently show with their
    /// content (ADR 0055 owner decision 76, ADR 0055 plan slice S46e): a
    /// pin whose message `local_account_id`'s history shows, admitted with
    /// effect or `EpochUnknown` (its chain's current profile not holding
    /// it) and not deleted -- the same test [`Self::pinned_messages`]
    /// applies, without opening or paging them. `pub(super)`:
    /// `super::projection::ScopedRoomUseCases::channels` reads this for
    /// each channel's own pinned count.
    pub(super) fn shown_pin_count(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        state: &ScopedSpaceState,
    ) -> Result<u32, ScopedRoomError> {
        let Some(history) = state.channel_history(local_account_id, channel_id) else {
            return Ok(0);
        };
        let targets: BTreeSet<RoomOperationId> = state
            .live_pins(channel_id)
            .map(|(_, target)| target)
            .collect();
        let mut count: u32 = 0;
        for target in targets {
            let Some(message) = self.resolve_message(room_id, channel_id, target)? else {
                continue;
            };
            if message.deleted || message.current.is_none() {
                continue;
            }
            if !history.shows(message.create.unsigned.id_body.created_at_ms) {
                continue;
            }
            count = count.saturating_add(1);
        }
        Ok(count)
    }

    /// The message create `message_id` names in `channel_id`, which a pin
    /// or an unpin acts on, and whether it currently shows deleted (design
    /// section 7, ADR 0055 plan slice S46e; `state` is governance only --
    /// access and whether the channel is live): refused with
    /// [`ScopedRoomError::NoChannelAccess`] when the local account does not
    /// read the channel, for a deleted channel or Space, and with
    /// [`ScopedRoomError::MessageIdNotFound`] for a message its history does
    /// not show.
    fn pin_target(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        message_id: RoomMessageId,
    ) -> Result<(RoomOperationId, bool), ScopedRoomError> {
        let account_id = self.local_account_id()?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        channel_settings::require_live_channel(state, channel_id)?;
        let history = state.channel_history(account_id, channel_id).ok_or(
            ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            },
        )?;
        // Pin and unpin call this with the room lock held.
        index::ensure_index_ready_held(&self.app, room_id)?;
        let found = index::listed_message(&self.app, room_id, channel_id, message_id)?
            .filter(|message| history.shows(message.created_at_ms))
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        Ok((found.create_operation_id, found.deleted))
    }
}

/// A pin or unpin changes the channel list's pinned count and the pinned
/// flag of the message it names.
fn pin_invalidations(room_id: RoomId, channel_id: RoomChannelId) -> Vec<StateInvalidationScope> {
    vec![
        StateInvalidationScope::Space { room_id },
        StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        },
    ]
}
