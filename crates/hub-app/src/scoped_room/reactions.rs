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
//! channel's content fold, and only when the toggle changes something: the
//! account's deciding reaction already reading as asked authors nothing.
//!
//! Every reaction stays in its channel's history for good, and one fold of
//! a channel holds at most `hub_room::MAX_SCOPED_SPACE_OPERATIONS`
//! operations, so a channel whose content fold holds more than four fifths
//! of that takes no more reactions ([`ScopedRoomError::ChannelHistoryFull`]),
//! leaving the rest to messages, edits and deletions.
//!
//! # Reading
//!
//! Which reactions count is decided on read, after decryption (owner
//! decision 74): of every reaction the channel's content fold admits with
//! effect to a message (`hub_room::ScopedSpaceState::reactions`) -- so a
//! reaction its author wrote above a denial's cutoff never counts -- each
//! (reacting account, emoji) pair's reaction with the greatest
//! `(created_at_ms, operation_id)` decides whether that account's reaction
//! with that emoji counts. Only what this device can decrypt counts: a
//! reaction whose object or epoch key it does not hold yet is left out, as
//! is one that does not decrypt to a reaction of its own target. A deleted
//! or held-back message shows none. A message shows at most
//! [`MAX_SCOPED_REACTION_CHIPS`] distinct emoji, in the order each was
//! first presented among the counted reactions.
//!
//! A reaction decrypts to the same facts every time, so each one is
//! decrypted once and kept in the store's reaction cache
//! (`hub_store::Store::put_room_scoped_reactions`); a page of messages reads
//! one cache prefix per message and, only for reactions not cached yet,
//! reads the channel's writer lanes once for the whole page, since a
//! reaction names no reactor its lane could be found by.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    bounded::BoundedBytes,
    channel_object::{
        ChannelObjectIdentity, ChannelObjectKind, derive_channel_object_commitment_digest,
    },
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    channel_reaction::{ChannelReactionEmoji, ChannelReactionPayload, validate_reaction_emoji},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{ScopedRejectReason, ScopedSpaceState};
use hub_store::{
    MAX_ROOM_SCOPED_REACTIONS_PER_PUT, RoomScopedAdmissionObject, RoomScopedReactionCacheEntry,
    RoomScopedReactionCacheError,
};

use super::{
    ScopedMessageView, ScopedProjectionError, ScopedReactionSummary, ScopedRoomError,
    ScopedRoomUseCases, authoring, channel_settings, require_admit, require_text_channel,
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
    /// message this device does not show
    /// ([`ScopedRoomError::MessageIdNotFound`]), shows as deleted
    /// ([`ScopedRoomError::MessageAlreadyDeleted`]) or holds back
    /// ([`ScopedRoomError::MessageHeldBack`]); and, once the toggle would
    /// change something, a channel whose history is nearly as large as one
    /// fold may be ([`ScopedRoomError::ChannelHistoryFull`]). Returns the
    /// reaction's own operation id.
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

        // The content fold again, now holding the lane this call opened and
        // any rotation of the channel's epoch; the reducer judges the rest.
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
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
        require_admit(&state, &signed)?;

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
    /// channel's content fold before anything is written: every refusal
    /// that method's doc lists but the emoji's own, in that order, and
    /// before the history's room whether the local account's deciding
    /// reaction with the emoji to the message already reads as asked.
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
        let content = authoring::fetch_channel_content(&self.app, room_id, channel_id)?;
        let state = content.state();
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
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::ADD_REACTIONS));
        if !reacts {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ));
        }
        let target = self
            .visible_message_create(room_id, channel_id, state, account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        let target_id = target.unsigned.operation_id;
        if state.is_message_deleted(target_id) {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: target_id,
            });
        }
        if !state.is_admitted(target_id) {
            return Err(ScopedRoomError::MessageHeldBack {
                room_id,
                channel_id,
                message_id,
            });
        }

        let known = self.decrypted_reactions(device, room_id, channel_id, state, &[target_id])?;
        let entries = known.get(&target_id).map_or(&[][..], Vec::as_slice);
        let own = winning_reactions(entries)
            .get(&(account_id, emoji.as_str()))
            .copied();
        match own {
            Some(entry) if entry.present == present => {
                return Ok(ReactionChange::Unchanged(entry.reaction_operation_id));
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
        let reduced_states = self.app.scoped_room_runtime.reduced_states();
        let ceiling = reduced_states.operation_ceiling();
        if content.operation_count().saturating_mul(5) > ceiling.saturating_mul(4) {
            return Err(ScopedRoomError::ChannelHistoryFull {
                room_id,
                channel_id,
            });
        }
        let created_ms = target.unsigned.id_body.created_at_ms;
        let floor_ms = own.map_or(created_ms, |entry| {
            created_ms.max(entry.created_at_ms.saturating_add(1))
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
    /// not show.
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
        let target_id = self
            .visible_message_create(room_id, channel_id, &state, local_account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?
            .unsigned
            .operation_id;
        if !shows_marks(&state, target_id) {
            return Ok(Vec::new());
        }
        let known = self.decrypted_reactions(device, room_id, channel_id, &state, &[target_id])?;
        let entries = known.get(&target_id).map_or(&[][..], Vec::as_slice);
        let mut reactors: Vec<&RoomScopedReactionCacheEntry> = winning_reactions(entries)
            .into_values()
            .filter(|entry| entry.present && entry.emoji == emoji)
            .collect();
        reactors.sort_by_key(|entry| reaction_position(entry));
        Ok(reactors
            .into_iter()
            .take(limit.clamp(1, MAX_SCOPED_MESSAGE_REACTORS))
            .map(|entry| entry.account_id)
            .collect())
    }

    /// Fills in each of `views`' reactions and pinned flag (ADR 0055 owner
    /// decisions 74 and 76) from `state`, `channel_id`'s content fold
    /// ([`authoring::fetch_channel_content_state`]) the views were opened
    /// against: a message that shows no content -- deleted, or held back --
    /// keeps neither. One reaction cache read per message, and one read of
    /// the channel's writer lanes for the whole page when any reaction is
    /// not cached yet (see the module doc).
    pub(super) fn mark_message_views(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        views: &mut [ScopedMessageView],
    ) -> Result<(), ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let pinned: BTreeSet<RoomOperationId> = state
            .live_pins(channel_id)
            .map(|(_, target)| target)
            .collect();
        let targets: Vec<RoomOperationId> = views
            .iter()
            .map(|view| view.create_operation_id)
            .filter(|target| shows_marks(state, *target))
            .collect();
        let mut reactions =
            self.decrypted_reactions(device, room_id, channel_id, state, &targets)?;
        for view in views.iter_mut() {
            let target = view.create_operation_id;
            if !shows_marks(state, target) {
                continue;
            }
            view.pinned = pinned.contains(&target);
            view.reactions = reactions
                .remove(&target)
                .map(|entries| reaction_summaries(&entries, local_account_id))
                .unwrap_or_default();
        }
        Ok(())
    }

    /// Every reaction to each of `targets` the content fold `state` admits
    /// with effect and this device can decrypt, by target (see the module
    /// doc): the cached ones read back, the others decrypted and cached. A
    /// full reaction cache only means the rows are decrypted again next
    /// time.
    fn decrypted_reactions(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        targets: &[RoomOperationId],
    ) -> Result<BTreeMap<RoomOperationId, Vec<RoomScopedReactionCacheEntry>>, ScopedRoomError> {
        let store = self.app.store();
        let mut decrypted: BTreeMap<RoomOperationId, Vec<RoomScopedReactionCacheEntry>> =
            BTreeMap::new();
        let mut missing: BTreeMap<RoomOperationId, RoomOperationId> = BTreeMap::new();
        for target in targets {
            let mut effective: BTreeSet<RoomOperationId> = state
                .reactions(*target)
                .filter(|reaction_id| state.is_effective(*reaction_id))
                .collect();
            if effective.is_empty() {
                continue;
            }
            let cached: Vec<RoomScopedReactionCacheEntry> = store
                .room_scoped_reactions(room_id, channel_id, *target)?
                .into_iter()
                .filter(|entry| effective.remove(&entry.reaction_operation_id))
                .collect();
            for reaction_id in effective {
                missing.insert(reaction_id, *target);
            }
            decrypted.insert(*target, cached);
        }
        if missing.is_empty() {
            return Ok(decrypted);
        }
        let opened = self.open_reactions(device, room_id, channel_id, &missing)?;
        for chunk in opened.chunks(MAX_ROOM_SCOPED_REACTIONS_PER_PUT) {
            match store.put_room_scoped_reactions(room_id, channel_id, chunk) {
                Ok(()) | Err(RoomScopedReactionCacheError::QuotaExceeded) => {}
                Err(error) => return Err(error.into()),
            }
        }
        for entry in opened {
            decrypted
                .entry(entry.target_create_operation_id)
                .or_default()
                .push(entry);
        }
        Ok(decrypted)
    }

    /// Decrypts each reaction `missing` names, to the target it names it
    /// under, out of `channel_id`'s writer lanes this store holds, read
    /// once and no further than the last one needed.
    fn open_reactions(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        missing: &BTreeMap<RoomOperationId, RoomOperationId>,
    ) -> Result<Vec<RoomScopedReactionCacheEntry>, ScopedRoomError> {
        let store = self.app.store();
        let mut remaining = missing.len();
        let mut opened = Vec::new();
        for lane in authoring::channel_writer_scopes(&self.app, room_id, channel_id)? {
            if remaining == 0 {
                break;
            }
            for operation in authoring::fetch_scope_operations(store, lane)? {
                let Some(target) = missing.get(&operation.unsigned.operation_id) else {
                    continue;
                };
                remaining = remaining.saturating_sub(1);
                let entry = self.open_reaction(device, room_id, channel_id, &operation, *target)?;
                opened.extend(entry);
            }
        }
        Ok(opened)
    }

    /// `operation`'s decrypted reaction to `target`, or `None` when this
    /// device cannot count it: its object or epoch key is not here yet, or
    /// it does not open to a well-formed reaction of `target` -- one bad
    /// reaction never fails a page.
    fn open_reaction(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation: &SignedRoomScopedOperation,
        target: RoomOperationId,
    ) -> Result<Option<RoomScopedReactionCacheEntry>, ScopedRoomError> {
        let Ok(publication) = decode_scoped_channel_publication(operation) else {
            return Ok(None);
        };
        if publication.kind != ChannelPublicationKind::REACTION
            || publication.original_create_operation_id != Some(target)
        {
            return Ok(None);
        }
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)?;
        let Some(object) = self.app.store().room_scoped_object(object_id)? else {
            return Ok(None);
        };
        let Some(epoch_key) =
            self.resolve_channel_epoch_key(room_id, channel_id, device, publication.epoch_id)?
        else {
            return Ok(None);
        };
        let Ok(plaintext) = hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        ) else {
            return Ok(None);
        };
        let Ok(payload) = decode_canonical_body::<ChannelReactionPayload>(&plaintext) else {
            return Ok(None);
        };
        if payload.target_create_operation_id != target {
            return Ok(None);
        }
        let body = &operation.unsigned.id_body;
        Ok(Some(RoomScopedReactionCacheEntry {
            target_create_operation_id: target,
            reaction_operation_id: operation.unsigned.operation_id,
            account_id: body.author_account_id,
            emoji: payload.emoji,
            present: payload.present,
            created_at_ms: body.created_at_ms,
        }))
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

/// Whether the message create `target` shows reactions and a pin in
/// `state`: admitted with effect and not deleted.
fn shows_marks(state: &ScopedSpaceState, target: RoomOperationId) -> bool {
    state.is_effective(target) && !state.is_message_deleted(target)
}

/// Where a reaction sorts among its reacting account's reactions with the
/// same emoji to the same message (ADR 0055 owner decision 74).
fn reaction_position(entry: &RoomScopedReactionCacheEntry) -> (u64, RoomOperationId) {
    (entry.created_at_ms, entry.reaction_operation_id)
}

/// Each (reacting account, emoji) pair's deciding reaction among `entries`
/// (ADR 0055 owner decision 74): its greatest [`reaction_position`].
fn winning_reactions(
    entries: &[RoomScopedReactionCacheEntry],
) -> BTreeMap<(AccountId, &str), &RoomScopedReactionCacheEntry> {
    let mut winners: BTreeMap<(AccountId, &str), &RoomScopedReactionCacheEntry> = BTreeMap::new();
    for entry in entries {
        let key = (entry.account_id, entry.emoji.as_str());
        let position = reaction_position(entry);
        let current = winners.get(&key).copied().map(reaction_position);
        if current.is_none_or(|current| position > current) {
            winners.insert(key, entry);
        }
    }
    winners
}

/// One emoji's chip while [`reaction_summaries`] counts it: the position of
/// its earliest counted reaction, how many accounts' reactions count and
/// whether the local account's does.
struct ReactionChip {
    first: (u64, RoomOperationId),
    count: u32,
    reacted_by_me: bool,
}

/// The chips `entries`, one message's decrypted reactions, show (ADR 0055
/// owner decision 74): each emoji some account's deciding reaction presents,
/// with how many accounts' do and whether `local_account_id`'s does, in the
/// order of each emoji's earliest counted reaction, at most
/// [`MAX_SCOPED_REACTION_CHIPS`].
fn reaction_summaries(
    entries: &[RoomScopedReactionCacheEntry],
    local_account_id: AccountId,
) -> Vec<ScopedReactionSummary> {
    let mut chips: BTreeMap<&str, ReactionChip> = BTreeMap::new();
    for ((account_id, emoji), entry) in winning_reactions(entries) {
        if !entry.present {
            continue;
        }
        let position = reaction_position(entry);
        let chip = chips.entry(emoji).or_insert(ReactionChip {
            first: position,
            count: 0,
            reacted_by_me: false,
        });
        chip.first = chip.first.min(position);
        chip.count = chip.count.saturating_add(1);
        chip.reacted_by_me |= account_id == local_account_id;
    }
    let mut ordered: Vec<(&str, ReactionChip)> = chips.into_iter().collect();
    ordered.sort_by_key(|(_, chip)| chip.first);
    ordered
        .into_iter()
        .take(MAX_SCOPED_REACTION_CHIPS)
        .map(|(emoji, chip)| ScopedReactionSummary {
            emoji: emoji.to_owned(),
            count: chip.count,
            reacted_by_me: chip.reacted_by_me,
        })
        .collect()
}
