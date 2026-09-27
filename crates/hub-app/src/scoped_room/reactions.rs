//! Reactions (ADR 0055 plan slice S42c, owner decisions 73 to 75): reacting
//! to a message, listing who reacted with one emoji, and the reaction chips
//! and pinned flag every read of a message carries.
//!
//! # Authoring
//!
//! [`ScopedRoomUseCases::set_reaction`] authors one `REACTION` publication
//! in the local account's own writer lane: its target create in clear, and
//! its emoji and present flag in a channel object encrypted under the
//! channel's current epoch, exactly as a message's text is. Adding and
//! withdrawing a reaction are the same publication, so a withdrawal leaks
//! nothing a reaction did not. A read-only (announcement) reader reacts
//! too, so the writer lane is opened first, as a moderator's delete opens
//! its own ([`ScopedRoomUseCases::delete_message`]) -- but only once
//! everything that would refuse the reaction has been checked against the
//! channel's governance and the content index, and only when the toggle
//! changes something: the account's deciding reaction already reading as
//! asked authors nothing. A reaction is judged by its lane position like
//! every writer-lane operation (ADR 0055 plan slice S46d), so a channel
//! takes reactions however long its history grows.
//!
//! # Reading
//!
//! Which reactions count is decided after decryption (owner decision 74),
//! by this device's decrypt worker (ADR 0055 plan slice S46f,
//! `super::derived`): of every reaction the content index gives effect on a
//! message -- so a reaction its author wrote above a denial's cutoff never
//! counts -- each (reacting account, emoji) pair's reaction with the greatest
//! `(created_at_ms, operation_id)` decides whether that account's reaction
//! with that emoji counts. Only what this device decrypted counts: a
//! reaction whose epoch key it does not hold yet counts once the key
//! arrives, and one that does not decrypt to a reaction of its own target
//! never does. A deleted or held-back message shows none. A message shows at
//! most [`MAX_SCOPED_REACTION_CHIPS`] distinct emoji, in the order each was
//! first presented among the counted reactions.
//!
//! Every read and toggle here runs one chunk of the worker first -- the
//! session runtime's worker task derives the rest in the background -- then
//! reads the winners and chips derived so far: one prefix of chips per
//! message on a page, never the channel's lanes. A reaction not derived yet
//! does not count; a toggle that finds its account's own reaction not
//! derived yet authors one, as a device that had not received it would.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    bounded::BoundedBytes,
    channel_object::{ChannelObjectIdentity, ChannelObjectKind},
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    channel_reaction::{ChannelReactionEmoji, ChannelReactionPayload, validate_reaction_emoji},
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{ScopedRejectReason, ScopedSpaceState};
use hub_store::RoomScopedAdmissionObject;

use super::{
    ScopedMessageView, ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, derived, index, require_text_channel,
};
use crate::StateInvalidationScope;

/// Bounds one [`ScopedRoomUseCases::message_reactors`] answer. A request
/// naming a larger `limit` is clamped down to this, never rejected.
pub const MAX_SCOPED_MESSAGE_REACTORS: usize = 100;

/// The most distinct emoji one message shows (ADR 0055 owner decision 74).
pub const MAX_SCOPED_REACTION_CHIPS: usize = 20;

/// What one [`ScopedRoomUseCases::set_reaction`] call asks for.
#[derive(Clone, Copy)]
struct ReactionToggle<'a> {
    room_id: RoomId,
    channel_id: RoomChannelId,
    message_id: RoomMessageId,
    emoji: &'a ChannelReactionEmoji,
    present: bool,
}

/// What a [`ReactionToggle`] changes (`ScopedRoomUseCases::reaction_change`).
enum ReactionChange {
    /// The local account's deciding reaction, this operation, already reads
    /// as asked: nothing is authored.
    Unchanged(RoomOperationId),
    /// A reaction to `target_id` is authored, created no earlier than
    /// `floor_ms`.
    Author {
        target_id: RoomOperationId,
        floor_ms: u64,
    },
}

impl ScopedRoomUseCases {
    /// Reacts to the message `message_id` names in `channel_id` with
    /// `emoji`, or withdraws that reaction when `present` is false (ADR 0055
    /// owner decisions 73 and 74; see the module doc): one `REACTION`
    /// publication in the local account's own writer lane, opened first if
    /// it has none, after the send path's rotation hook
    /// ([`Self::refresh_channel_epoch`]).
    ///
    /// A toggle that would change nothing -- the local account's deciding
    /// reaction with `emoji` to the message already presents it, or already
    /// withdraws it -- authors nothing and returns that reaction's own
    /// operation id; withdrawing a reaction the local account never made is
    /// refused with [`ScopedRoomError::ReactionNotFound`].
    ///
    /// Its creation time is floored just past the local account's own
    /// latest reaction with `emoji` to the message, so the newest toggle of
    /// this account wins on every device whatever this device's clock says,
    /// and never below the message's own.
    ///
    /// Refused before anything is written, the writer lane included, as a
    /// typed [`ScopedRoomError`]: an emoji that is not one grapheme cluster
    /// of at most 64 bytes ([`ScopedRoomError::Limit`],
    /// [`ScopedRoomError::Reaction`]); a device whose account is no member; a
    /// deleted channel or Space; a voice channel
    /// ([`ScopedRoomError::Rejected`] with `VoiceChannelContent`); an account
    /// that does not read the channel or lacks `add_reactions`
    /// ([`ScopedRoomError::Rejected`] with `ReactionPermissionDenied`); a
    /// message this device does not list
    /// ([`ScopedRoomError::MessageIdNotFound`]), shows as deleted
    /// ([`ScopedRoomError::MessageAlreadyDeleted`]) or holds back
    /// ([`ScopedRoomError::MessageHeldBack`]). Returns the reaction's own
    /// operation id.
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
        let toggle = ReactionToggle {
            room_id,
            channel_id,
            message_id,
            emoji: &emoji,
            present,
        };
        let (target_id, floor_ms) = match self.reaction_change(device, &toggle)? {
            ReactionChange::Unchanged(operation_id) => return Ok(operation_id),
            ReactionChange::Author {
                target_id,
                floor_ms,
            } => (target_id, floor_ms),
        };
        self.ensure_writer_lane(device, room_id, channel_id, now_ms)?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        // The channel's governance again, now holding any rotation of its
        // epoch; the content index judges the reaction itself.
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_text_channel(&state, channel_id)?;
        let Some(membership) = state.channel_lane_basis(channel_id, account_id) else {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        };
        let Some(epoch) = state.channel_key_epoch(channel_id) else {
            return Err(ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            });
        };
        let epoch_id = epoch.epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;
        let created_at_ms = now_ms.max(floor_ms);

        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let object_identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: ChannelObjectKind::REACTION,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: None,
        };
        let payload = ChannelReactionPayload {
            version: WireVersion::new(),
            target_create_operation_id: target_id,
            emoji,
            present,
        };
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &object_identity,
            &encode_canonical_body(&payload)?,
            &mut entropy,
        )?;

        let publication = ChannelObjectPublication {
            version: WireVersion::new(),
            kind: ChannelPublicationKind::REACTION,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: Some(target_id),
            epoch_id,
        };
        let authority = authoring::writer_authority(room_id, channel_id, membership)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        // ADR 0055 plan slice S46d: judged by its lane position in the
        // content index, never by a fold of the channel's content.
        index::require_content(&self.app, room_id, &signed)?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let object = RoomScopedAdmissionObject {
            commitment: encrypted.commitment.clone(),
            ciphertext: encrypted.ciphertext.clone(),
        };
        // A reaction changes only the message it names.
        self.commit_one(
            room_id,
            signed,
            vec![object],
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        )?;
        Ok(operation_id)
    }

    /// What [`Self::set_reaction`]'s `toggle` changes, judged by the
    /// channel's governance and the content index before anything is
    /// written: every refusal that method's doc lists but the emoji's own,
    /// in that order, then -- once one chunk of this device's decrypt worker
    /// has run -- whether the local account's deciding reaction with the
    /// emoji to the message, as derived so far, already reads as asked.
    fn reaction_change(
        &self,
        device: &DeviceKeyBundle,
        toggle: &ReactionToggle<'_>,
    ) -> Result<ReactionChange, ScopedRoomError> {
        let ReactionToggle {
            room_id,
            channel_id,
            message_id,
            emoji,
            present,
        } = *toggle;
        let account_id = self.local_account_id()?;
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_text_channel(&state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        let reacts = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::ADD_REACTIONS));
        if !reacts {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ));
        }
        let target = self
            .visible_message(room_id, channel_id, &state, account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        let target_id = target.create_operation_id;
        if target.deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: target_id,
            });
        }
        if !target.shown {
            return Err(ScopedRoomError::MessageHeldBack {
                room_id,
                channel_id,
                message_id,
            });
        }

        self.run_decrypt_chunk(device, room_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;
        let own = derived::winner(
            self.app.store(),
            topic,
            target_id,
            account_id,
            emoji.as_str(),
        )?;
        match own {
            Some(own) if own.present == present => {
                return Ok(ReactionChange::Unchanged(own.operation_id));
            }
            None if !present => {
                return Err(ScopedRoomError::ReactionNotFound {
                    room_id,
                    channel_id,
                    message_id,
                });
            }
            _ => {}
        }
        let created_ms = target.created_at_ms;
        let floor_ms = own.map_or(created_ms, |own| {
            created_ms.max(own.created_at_ms.saturating_add(1))
        });
        Ok(ReactionChange::Author {
            target_id,
            floor_ms,
        })
    }

    /// Every account whose reaction with `emoji` to the message `message_id`
    /// names in `channel_id` counts (see the module doc), in the order they
    /// reacted, at most `limit` clamped into `1..=`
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
        Ok(derived::reactors(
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
    /// and one prefix of chips per message (see the module doc).
    pub(super) fn mark_message_views(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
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
        for view in views.iter_mut() {
            let target = view.create_operation_id;
            if !index::shows_marks(&self.app, room_id, channel_id, target)? {
                continue;
            }
            view.pinned = pinned.contains(&target);
            view.reactions = derived::chips(
                store,
                topic,
                target,
                local_account_id,
                MAX_SCOPED_REACTION_CHIPS,
            )?;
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
        state: &ScopedSpaceState,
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
