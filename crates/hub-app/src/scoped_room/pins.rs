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
//! effect and not deleted -- as each message's pinned flag
//! (`super::reactions`), its channel's pinned count (`super::projection`)
//! and [`ScopedRoomUseCases::pinned_messages`], the newest
//! [`MAX_SCOPED_PINNED_MESSAGES`] of them.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    ids::{RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_scoped_control::{
        RoomMessagePinnedAction, RoomMessageUnpinnedAction, RoomScopedControlAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedSpaceState;

use super::{
    ScopedMessageView, ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, delivery::ScopedDeliveryWatermarks, denial, require_admit,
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
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let target = self.pin_target(room_id, channel_id, &state, message_id)?;
        if state.is_message_deleted(target) {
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
            authoring::channel_scope(room_id, channel_id),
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
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let target = self.pin_target(room_id, channel_id, &state, message_id)?;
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

        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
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
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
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

        let visible =
            self.visible_message_operations(room_id, channel_id, &state, local_account_id)?;
        let store = self.app.store();
        let channel = authoring::channel_scope(room_id, channel_id);
        let mut newest: Vec<((u64, RoomOperationId), &SignedRoomScopedOperation)> = Vec::new();
        for (message, pins) in shown_pins(&state, channel_id, &visible) {
            let mut latest = None;
            for pin_operation_id in pins {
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
            newest.iter().map(|(_, message)| *message),
        )?;
        let mut views = Vec::with_capacity(newest.len());
        for (_, message) in newest {
            views.push(self.open_scoped_message_view(
                device,
                room_id,
                &state,
                message,
                deliveries.delivery(message),
            )?);
        }
        self.mark_message_views(device, room_id, channel_id, &state, &mut views)?;
        Ok(views)
    }

    /// The message create `message_id` names in `channel_id`, which a pin
    /// or an unpin acts on, checked against `state`, the channel's content
    /// fold: refused with [`ScopedRoomError::NoChannelAccess`] when the local
    /// account does not read the channel, for a deleted channel or Space,
    /// and with [`ScopedRoomError::MessageIdNotFound`] for a message its
    /// history does not show.
    fn pin_target(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        message_id: RoomMessageId,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        channel_settings::require_live_channel(state, channel_id)?;
        let target = self
            .visible_message_create(room_id, channel_id, state, account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        Ok(target.unsigned.operation_id)
    }
}

/// The messages among `visible` -- `channel_id`'s messages its reader's
/// history shows -- that a live pin names and that show with their content,
/// admitted with effect and not deleted in `state`, each with every live pin
/// of it (ADR 0055 owner decision 76): what a channel shows as pinned.
pub(super) fn shown_pins<'a>(
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
    visible: &'a [SignedRoomScopedOperation],
) -> Vec<(&'a SignedRoomScopedOperation, BTreeSet<RoomOperationId>)> {
    let mut pins: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = BTreeMap::new();
    for (pin_operation_id, target) in state.live_pins(channel_id) {
        pins.entry(target).or_default().insert(pin_operation_id);
    }
    if pins.is_empty() {
        return Vec::new();
    }
    visible
        .iter()
        .filter_map(|message| {
            let target = message.unsigned.operation_id;
            if !state.is_effective(target) || state.is_message_deleted(target) {
                return None;
            }
            pins.remove(&target).map(|pins| (message, pins))
        })
        .collect()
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
