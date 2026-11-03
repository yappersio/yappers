//! Pins (ADR 0055 plan slice S42c, owner decision 76): pinning and
//! unpinning a message and listing a channel's pinned messages.
//!
//! A channel's pins are an observed-remove set in its authority scope: a
//! `MESSAGE_PINNED` names a message create, and a `MESSAGE_UNPINNED` ends
//! one pin it saw. Both need `delete_others_messages` and access to the
//! channel, which the room's governance decides
//! ([`ScopedRoomError::Rejected`] with `PinPermissionDenied`). Governance
//! never resolves what a pin names, so the read side does: a channel shows
//! the pins whose messages this device shows with their content -- in its
//! reader's history, admitted with effect (or `EpochUnknown`) and not
//! deleted -- as each message's pinned flag (`super::reactions`), its
//! channel's pinned count (`super::projection`) and
//! [`ScopedRoomUseCases::pinned_messages`], newest pin first, a page of at
//! most [`MAX_SCOPED_PINNED_PAGE_MESSAGES`] at a time: every pin shows, the
//! oldest a page or more further on.
//!
//! ADR 0055 plan slice S46e: which messages resolve, show or are deleted
//! comes from the content index (design section 7, `super::index`), never a
//! content fold -- the live pin *set* itself is governance
//! (`hub_room::GovernanceState::live_pins`).

use super::index::PermissionTarget;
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
use hub_room::{GovernanceState, ScopedChannelHistory};

use super::{
    ScopedMessageCursor, ScopedMessageView, ScopedProjectionError, ScopedRoomError,
    ScopedRoomUseCases, authoring, channel_settings, delivery::ScopedDeliveryWatermarks,
    governance, index,
};
use crate::StateInvalidationScope;

/// Bounds one [`ScopedRoomUseCases::pinned_messages`] page (ADR 0055 owner
/// decision 76); the next page goes on past it.
pub const MAX_SCOPED_PINNED_PAGE_MESSAGES: usize = 50;
type ShownPin = (index::TimelinePosition, index::ResolvedMessage);

/// One page of a channel's pinned messages, newest pin first. `next_cursor`,
/// the last listed pin's `(pinned at, pin operation)` position, is `Some`
/// iff older pins remain; handed back as `before`, it lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPinnedPage {
    pub messages: Vec<ScopedMessageView>,
    pub next_cursor: Option<ScopedMessageCursor>,
}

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
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if !state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|mask| {
                mask.contains(hub_core::room_permissions::RoomPermissions::PIN_MESSAGES)
            })
        {
            return Err(ScopedRoomError::Rejected(
                hub_room::ScopedRejectReason::PinPermissionDenied,
            ));
        }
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
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::message_pinned(&action)?;
        let pin = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let pin_operation_id = pin.unsigned.operation_id;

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
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if !state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|mask| {
                mask.contains(hub_core::room_permissions::RoomPermissions::PIN_MESSAGES)
            })
        {
            return Err(ScopedRoomError::Rejected(
                hub_room::ScopedRejectReason::PinPermissionDenied,
            ));
        }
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
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::message_unpinned(&action)?;
            let unpin = governance::sign(
                &self.app,
                device,
                channel,
                &local_authority,
                &control,
                &unpins,
                now_ms,
            )?;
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

    /// A page of `channel_id`'s pinned messages, newest pin first: the
    /// messages live pins name that this device shows with its content (see
    /// the module doc), each ordered by the latest live pin of it, at most
    /// [`MAX_SCOPED_PINNED_PAGE_MESSAGES`] of those older than `before`
    /// (all of them for `None`). Each view is exactly the one
    /// [`Self::messages`] shows, reactions included. Refused like
    /// [`Self::messages`].
    pub fn pinned_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        before: Option<ScopedMessageCursor>,
    ) -> Result<ScopedPinnedPage, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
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
        let mut newest = self.newest_shown_pins(room_id, channel_id, &state, history)?;
        if let Some(before) = before {
            let before = (before.created_at_ms(), before.operation_id());
            newest.retain(|(position, _)| *position < before);
        }
        let next_cursor = (newest.len() > MAX_SCOPED_PINNED_PAGE_MESSAGES).then(|| {
            let (pinned_at_ms, pin_operation_id) = newest[MAX_SCOPED_PINNED_PAGE_MESSAGES - 1].0;
            ScopedMessageCursor::new(pinned_at_ms, pin_operation_id)
        });
        newest.truncate(MAX_SCOPED_PINNED_PAGE_MESSAGES);
        let store = self.app.store();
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
        // Test round 1, T34: a pinned message waiting for review shows only
        // to its author and to a reviewer, as on the page.
        let reader = self.held_reader(&state)?;
        views.retain(|view| reader.shows(view));
        Ok(ScopedPinnedPage {
            messages: views,
            next_cursor,
        })
    }

    /// How many of `channel_id`'s live pins currently show with their
    /// content (ADR 0055 owner decision 76, ADR 0055 plan slice S46e):
    /// [`Self::newest_shown_pins`]'s own count, so this can never disagree
    /// with what [`Self::pinned_messages`] lists over all its pages (review
    /// round 2). `pub(super)`:
    /// `super::projection::ScopedRoomUseCases::channels` reads this for
    /// each channel's own pinned count.
    pub(super) fn shown_pin_count(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        state: &GovernanceState,
    ) -> Result<u32, ScopedRoomError> {
        let Some(history) = state.channel_history(local_account_id, channel_id) else {
            return Ok(0);
        };
        let newest = self.newest_shown_pins(room_id, channel_id, state, history)?;
        Ok(u32::try_from(newest.len()).unwrap_or(u32::MAX))
    }

    /// `channel_id`'s live pins that currently show, newest pin first, each
    /// with its latest live pin's position (review round 2): the one
    /// selection both [`Self::pinned_messages`] (which pages through and
    /// opens them) and [`Self::shown_pin_count`] (which only counts them)
    /// share, so the two can never differ. Groups live pins by the message they name, resolves each
    /// target once, drops one that does not show (deleted, held back, or
    /// outside `history`), then ranks what remains by its own latest live
    /// pin's `(created_at_ms, operation_id)` -- never by target operation
    /// id, which carries no pin-recency meaning at all.
    fn newest_shown_pins(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        history: ScopedChannelHistory,
    ) -> Result<Vec<ShownPin>, ScopedRoomError> {
        let channel = authoring::channel_scope(room_id, channel_id);
        let store = self.app.store();
        let mut pins_by_target: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> =
            BTreeMap::new();
        for (pin_operation_id, target) in state.live_pins(channel_id) {
            pins_by_target
                .entry(target)
                .or_default()
                .insert(pin_operation_id);
        }
        let mut newest: Vec<ShownPin> = Vec::new();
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
        Ok(newest)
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
        state: &GovernanceState,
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
