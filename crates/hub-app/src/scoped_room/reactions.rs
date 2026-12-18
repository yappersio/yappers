//! Reactions (ADR 0055 plan slice S42c, owner decisions 73 to 75; #51):
//! reacting to a message, listing who reacted with one emoji, and the
//! reaction chips and pinned flag every read of a message carries.
//!
//! # Authoring
//!
//! [`ScopedRoomUseCases::set_reaction`] changes the local account's one
//! reaction state on the message (`super::reaction_states`): its whole emoji
//! set, at most [`MAX_REACTION_STATE_EMOJI`], sealed under the message's own
//! epoch key and signed by this device, at one revision past the greatest
//! this device holds of it. Adding and withdrawing an emoji are the same
//! record, so a withdrawal leaks nothing a reaction did not. A read-only
//! (announcement) reader reacts too: a state needs no writer lane. Only a
//! toggle that changes something is written; the record goes to the
//! session peers after a 2 s debounce (`super::reaction_sync`).
//!
//! # Reading
//!
//! A message shows the emoji the chips count: each state whose reactor may
//! react in the channel, while the message shows undeleted, at most
//! [`MAX_SCOPED_REACTION_CHIPS`] distinct emoji -- the most counted, then
//! the earliest reacted -- in the order each was first reacted with. Only what this device decrypted counts. Every read runs one
//! chunk of the decrypt worker first, and asks its session peers for the
//! states of the messages it shows (`super::reaction_sync::want`).

use super::index::PermissionTarget;
use std::{collections::BTreeSet, sync::PoisonError};

use hub_core::{
    bounded::BoundedVec,
    channel_reaction::{ChannelReactionEmoji, ChannelReactionError, validate_reaction_emoji},
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scoped_reaction::{
        MAX_REACTION_STATE_EMOJI, ReactedEmoji, ReactionSealHeader, ReactionSetPayload,
        ReactionStateExt, RoomScopedReactionState, RoomScopedReactionStateUnsigned, seal_aad,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_room::{GovernanceState, ScopedRejectReason};

use super::{
    ScopedMessageView, ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, governance, index, poll_states, poll_sync, reaction_states, reaction_sync,
    require_text_channel,
};
use crate::StateInvalidationScope;

/// Bounds one [`ScopedRoomUseCases::message_reactors`] answer. A request
/// naming a larger `limit` is clamped down to this, never rejected.
pub const MAX_SCOPED_MESSAGE_REACTORS: usize = 100;

/// The most distinct emoji one message shows (ADR 0055 owner decision 74).
pub const MAX_SCOPED_REACTION_CHIPS: usize = 20;

/// A reaction state's own id: what [`ScopedRoomUseCases::set_reaction`]
/// answers.
fn state_id(record: &RoomScopedReactionState) -> Result<RoomOperationId, ScopedRoomError> {
    Ok(RoomOperationId::from_bytes(blake3::derive_key(
        "hub.room-scoped-reaction-state-id.v1",
        &encode_canonical_body(record)?,
    )))
}

impl ScopedRoomUseCases {
    /// Reacts to the message `message_id` names in `channel_id` with
    /// `emoji`, or withdraws that reaction when `present` is false (see the
    /// module doc): one new reaction state of the local account on the
    /// message, written here at once and sent after the debounce.
    ///
    /// A toggle that would change nothing -- the local account's state
    /// already holds `emoji`, or holds no such emoji to withdraw -- writes
    /// nothing and answers the state's id; a withdrawal on a message the
    /// account holds no state of is refused with
    /// [`ScopedRoomError::ReactionNotFound`]. A state holding
    /// [`MAX_REACTION_STATE_EMOJI`] emoji takes no other
    /// ([`ScopedRoomError::Reaction`]).
    ///
    /// Refused before anything is written, as a typed [`ScopedRoomError`]:
    /// an emoji that is not one grapheme cluster of at most 64 bytes
    /// ([`ScopedRoomError::Limit`], [`ScopedRoomError::Reaction`]); a device
    /// whose account is no member; a deleted channel or Space; a voice
    /// channel ([`ScopedRoomError::Rejected`] with `VoiceChannelContent`);
    /// an account that does not read the channel or lacks `add_reactions`
    /// ([`ScopedRoomError::Rejected`] with `ReactionPermissionDenied`); a
    /// message this device does not list
    /// ([`ScopedRoomError::MessageIdNotFound`]), shows as deleted
    /// ([`ScopedRoomError::MessageAlreadyDeleted`]) or holds back
    /// ([`ScopedRoomError::MessageHeldBack`]). Returns the state's id.
    #[allow(clippy::too_many_arguments)]
    pub fn set_reaction(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        emoji: &str,
        present: bool,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let emoji = reaction_emoji(emoji)?;
        self.settle_permissions(room_id, PermissionTarget::Channel(channel_id))?;
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        // Moderation pack: a member in timeout reacts to nothing.
        if let Some(until_ms) =
            super::member_moderation::timed_out_until(&state, account_id, now_ms)
        {
            return Err(ScopedRoomError::TimedOut { room_id, until_ms });
        }
        let target_id = self.reaction_target(&state, room_id, channel_id, message_id)?;
        self.run_decrypt_chunk(device, room_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;

        let owner = self.room_owner(room_id)?;
        let guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut batch = index::IndexBatch::new(&self.app, room_id);
        reaction_states::clear_stale_state(batch.rows(), topic, target_id, account_id)?;
        let held = reaction_states::get(batch.rows(), topic, target_id, account_id)?;
        let membership = state
            .membership(account_id)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ))?;
        // A state of an earlier incarnation counts for nothing: a rejoined
        // member starts afresh.
        let current = held
            .as_ref()
            .filter(|held| held.record.unsigned.membership_operation_id == membership);
        let mut set = current.map(|held| held.set.clone()).unwrap_or_default();
        let mut before: Vec<String> = set.iter().map(|(name, _)| name.clone()).collect();
        before.sort();
        let has = set.iter().any(|(name, _)| name == emoji.as_str());
        match (current, has, present) {
            (Some(held), true, true) | (Some(held), false, false) => {
                return state_id(&held.record);
            }
            (None, _, false) => {
                return Err(ScopedRoomError::ReactionNotFound {
                    room_id,
                    channel_id,
                    message_id,
                });
            }
            _ => {}
        }
        if present {
            if set.len() >= MAX_REACTION_STATE_EMOJI {
                return Err(ChannelReactionError::TooManyEmoji.into());
            }
            set.push((emoji.as_str().to_owned(), now_ms.max(1)));
        } else {
            set.retain(|(name, _)| name != emoji.as_str());
        }
        let found =
            batch
                .reaction_target(target_id)?
                .ok_or(ScopedRoomError::MessageIdNotFound {
                    room_id,
                    channel_id,
                    message_id,
                })?;
        let epoch_id = found.epoch;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;
        let revision = held
            .as_ref()
            .map_or(0, |held| held.record.unsigned.revision)
            .saturating_add(1);
        let reactions = set
            .iter()
            .map(|(name, at)| {
                Ok(ReactedEmoji {
                    emoji: ChannelReactionEmoji::new(name.clone())?,
                    reacted_at_ms: *at,
                })
            })
            .collect::<Result<Vec<_>, ScopedRoomError>>()?;
        let payload = ReactionSetPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            reactions: BoundedVec::new(reactions)?,
        };
        let header = ReactionSealHeader {
            room_id,
            channel_id,
            target_create_operation_id: target_id,
            reactor_account_id: account_id,
        };
        let aad = seal_aad(&header, device.device_id(), device.generation(), revision);
        let sealed = hub_crypto::seal_reaction_set(
            &epoch_key,
            &header,
            &aad,
            &encode_canonical_body(&payload)?,
            &mut OsEntropy,
        )?;
        let record = device.sign_room_scoped_reaction_state(RoomScopedReactionStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            target_create_operation_id: target_id,
            reactor_account_id: account_id,
            membership_operation_id: membership,
            device_id: device.device_id(),
            device_generation: device.generation(),
            revision,
            sealed,
            ext: ReactionStateExt::default(),
        })?;
        let set = reaction_states::entries_of(&payload, found.created_at_ms);
        let old = held
            .as_ref()
            .map(reaction_states::StoredState::counted_entries)
            .unwrap_or_default();
        let counts = reaction_states::reacts(&state, channel_id, account_id);
        let new = if counts { set.clone() } else { Vec::new() };
        let counted =
            reaction_states::count(batch.rows(), topic, target_id, account_id, &old, &set, &new)?;
        reaction_states::put(
            batch.rows(),
            topic,
            &reaction_states::StoredState {
                pending: false,
                counted,
                set,
                record: record.clone(),
            },
        )?;
        // P2: a reaction below an after-cursor changes what that reader already shows.
        batch.note_channel_changed(channel_id)?;
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index(&delta)?;
        drop(guard);
        let _ = self.app.publish_state_invalidation(
            account_id,
            [StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        );
        reaction_sync::authored(&self.app, room_id, topic, target_id, before);
        state_id(&record)
    }

    /// The message a toggle names, judged by the channel's governance and
    /// the content index before anything is written: every refusal
    /// [`Self::set_reaction`]'s doc lists but the emoji's own, in that
    /// order. Returns its create.
    fn reaction_target(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        authoring::require_space_member(state, room_id, account_id)?;
        require_text_channel(state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        let reacts = state
            .channel_permissions(account_id, channel_id)
            .is_some_and(|held| held.contains(RoomPermissions::ADD_REACTIONS));
        if !reacts {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ));
        }
        let target = self
            .visible_message(room_id, channel_id, state, account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        if target.deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: target.create_operation_id,
            });
        }
        if !target.shown {
            return Err(ScopedRoomError::MessageHeldBack {
                room_id,
                channel_id,
                message_id,
            });
        }
        Ok(target.create_operation_id)
    }

    /// Every account whose state counts `emoji` on the message `message_id`
    /// names in `channel_id` (see the module doc), in the order they reacted
    /// with it, at most `limit` clamped into `1..=`
    /// [`MAX_SCOPED_MESSAGE_REACTORS`]. Empty for a deleted or held-back
    /// message. Refused like [`Self::messages`] for an account that does not
    /// read the channel, for a deleted channel or Space, and with
    /// [`ScopedRoomError::MessageIdNotFound`] for a message this device does
    /// not list.
    pub fn message_reactors(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        emoji: &str,
        limit: usize,
    ) -> Result<Vec<AccountId>, ScopedProjectionError> {
        let emoji = reaction_emoji(emoji)?;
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
        let target = self
            .visible_message(room_id, channel_id, &state, local_account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        if !target.shown || target.deleted {
            return Ok(Vec::new());
        }
        self.run_decrypt_chunk(device, room_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;
        self.settle_reaction_targets(room_id, topic, &[target.create_operation_id])?;
        Ok(reaction_states::reactors(
            self.app.store(),
            topic,
            target.create_operation_id,
            emoji.as_str(),
            limit.clamp(1, MAX_SCOPED_MESSAGE_REACTORS),
        )?)
    }

    /// Fills in each of `views`' reactions and pinned flag (ADR 0055 owner
    /// decisions 74 and 76), the pins from `state`, `channel_id`'s
    /// governance as the views were read with, once one chunk of this
    /// device's decrypt worker has run: a message that shows no content --
    /// deleted, or held back -- keeps neither. One read of the content index
    /// and one prefix of chips per message, and one want of the shown
    /// messages' states (see the module doc). Then each
    /// reply's target is resolved (test round 1, T20, `super::replies`).
    pub(super) fn mark_message_views(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        views: &mut [ScopedMessageView],
    ) -> Result<(), ScopedRoomError> {
        if views.is_empty() {
            return Ok(());
        }
        let local_account_id = self.local_account_id()?;
        self.run_decrypt_chunk(device, room_id)?;
        let pinned: BTreeSet<RoomOperationId> = state
            .live_pins(channel_id)
            .map(|(_, target)| target)
            .collect();
        let topic = index::channel_topic(room_id, channel_id)?;
        let store = self.app.store();
        // Resolve role mentions from this page's governance snapshot. Never
        // load or rank the Space's role catalog for an individual message.
        let roles = state.member_roles(local_account_id);
        let role_names: Vec<_> = roles
            .iter()
            .filter_map(|id| state.role(*id).map(|role| role.name))
            .collect();
        #[cfg(feature = "test-hooks")]
        self.count_assigned_roles(roles.len(), role_names.len());
        let mut shown = Vec::with_capacity(views.len());
        for view in views.iter() {
            if index::shows_marks(&self.app, room_id, channel_id, view.create_operation_id)? {
                shown.push(view.create_operation_id);
            }
        }
        self.settle_reaction_targets(room_id, topic, &shown)?;
        let mut poll_targets = Vec::new();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            });
        for view in views.iter_mut() {
            // docs/design/threads.md: a message whose content does not show
            // here is still known in its thread once it was opened once.
            if view.thread_id.is_none()
                && let Some(raw) = store.room_scoped_index_get(
                    hub_store::RoomScopedIndexTable::ThreadOf,
                    &hub_store::thread_of_key(view.create_operation_id),
                )?
                && let Some(thread) = raw.get(32..64)
            {
                let mut id = [0_u8; 32];
                id.copy_from_slice(thread);
                view.thread_id = Some(RoomOperationId::from_bytes(id));
            }
            if view
                .thread_id
                .is_none_or(|thread| thread == view.create_operation_id)
                && let Some(thread) = state.thread_of_anchor(channel_id, view.create_operation_id)
            {
                let summary = self.thread_summary(
                    Some(device),
                    room_id,
                    state,
                    local_account_id,
                    topic,
                    thread,
                    now_ms,
                )?;
                if (!summary.hidden || summary.can_manage) && !summary.hidden_for_me {
                    view.thread = Some(Box::new(summary));
                }
            }
            view.role_mention = !view.newcomer
                && !view.blocked_author
                && view.review.is_none()
                && view.author_account_id != local_account_id
                && matches!(&view.content, super::projection::ScopedMessageContent::Available { text: Some(text), .. }
                if view.references.iter().any(|reference| {
                    matches!(&reference.target, super::text_refs::ScopedTextReferenceTarget::Role { role_id } if roles.contains(role_id))
                }) || super::text_refs::ScopedTextReference::any_plain_text(text, &view.references, |plain| {
                    plain.contains('@') && role_names.iter().any(|name| crate::sibling_wake::mentions_name(plain, name.as_str()))
                }));
            let target = view.create_operation_id;
            if !shown.contains(&target) {
                view.poll = None;
                continue;
            }
            view.pinned = pinned.contains(&target);
            view.reactions = reaction_states::chips(
                store,
                topic,
                target,
                local_account_id,
                MAX_SCOPED_REACTION_CHIPS,
            )?;
            if view.poll.is_some() {
                view.poll = poll_states::view(
                    store,
                    topic,
                    target,
                    local_account_id,
                    view.author_account_id,
                    state,
                    channel_id,
                )?;
                // External findings 5, B9: the card's text passes the word filter and AutoMod
                // as the message's own does.
                if let Some(poll) = view.poll.as_mut()
                    && let Some(held) =
                        self.filter_poll(state, room_id, channel_id, target, poll)?
                {
                    match view.review.as_mut() {
                        Some(review) => {
                            for entry in held.entries {
                                if !review.entries.contains(&entry) {
                                    review.entries.push(entry);
                                }
                            }
                            for reason in held.reasons {
                                if !review.reasons.contains(&reason) {
                                    review.reasons.push(reason);
                                }
                            }
                        }
                        None => view.review = Some(held),
                    }
                }
                poll_targets.push(target);
            }
        }
        reaction_sync::want(&self.app, room_id, channel_id, &shown);
        poll_sync::want(&self.app, room_id, channel_id, &poll_targets);
        self.mark_replies(device, room_id, channel_id, state, views)
    }

    /// Read-through repair touches only the requested messages, never a reactor's history.
    pub(super) fn settle_reaction_targets(
        &self,
        room: RoomId,
        topic: hub_core::ids::RoomScopeId,
        targets: &[RoomOperationId],
    ) -> Result<(), ScopedRoomError> {
        if targets.is_empty() {
            return Ok(());
        }
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut batch = index::IndexBatch::new(&self.app, room);
        let ready = reaction_states::settle_targets(batch.rows(), topic, targets, 128)?;
        if batch.rows().has_writes() {
            self.app
                .store()
                .commit_room_scoped_index(&batch.into_delta()?)?;
        }
        if !ready {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        Ok(())
    }

    /// The message `message_id` names in `channel_id` as `account_id`'s
    /// history of the channel shows it (ADR 0055 plan slice S35): any for a
    /// reader of the whole retained history, only one created from its
    /// anchor on for one reading from its join or grant on, and none for an
    /// account without access.
    fn visible_message(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        account_id: AccountId,
        message_id: RoomMessageId,
    ) -> Result<Option<index::ListedMessage>, ScopedRoomError> {
        let Some(history) = state.channel_history(account_id, channel_id) else {
            return Ok(None);
        };
        Ok(
            index::listed_message(&self.app, room_id, channel_id, message_id)?
                .filter(|listed| history.shows(listed.created_at_ms)),
        )
    }
}

/// `emoji` as a reaction carries it: one extended grapheme cluster of at
/// most [`hub_core::channel_reaction::CHANNEL_REACTION_EMOJI_BYTES`] bytes,
/// free of whitespace and control characters.
fn reaction_emoji(emoji: &str) -> Result<ChannelReactionEmoji, ScopedRoomError> {
    let emoji = ChannelReactionEmoji::new(emoji.to_owned())?;
    validate_reaction_emoji(emoji.as_str())?;
    Ok(emoji)
}
