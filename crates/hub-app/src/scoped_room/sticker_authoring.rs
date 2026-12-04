//! Sticker authoring and the Space pack (test round 1, GIFs, design slice
//! D8).
//!
//! A sticker message is an ordinary attachment message carrying exactly one
//! still WebP and the even `sticker` marker, so an older client sees a plain
//! image file. The Space pack reuses the hidden expressions channel: every
//! item is one such message there, listed up to
//! [`hub_core::limits::SPACE_EXPRESSIONS_MAX_ITEMS`] and removed by deleting
//! its message. Sending a pack item into a channel makes the one encrypted
//! copy that channel and epoch need; a later send of the same sticker by the
//! same account in the same context reuses that account's own attachment
//! origin once its bytes check out, so the pack is one blob per item and a
//! channel is one blob per sticker and sender.
//!
//! The expressions channel has its own write rule: `manage_expressions`
//! alone, never `send_message` or `attach_files` stacked on top (the channel
//! exists only to hold the pack). Outside it, a sticker needs both ordinary
//! bits like any attachment.

use hub_core::{
    bounded::BoundedVec,
    channel_message_payload::{
        ChannelMessageAttachmentReference, ChannelMessagePayload, ChannelMessagePayloadExt,
    },
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    content::ContentFileName,
    ids::{RoomChannelId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
    sticker::{STICKER_MAX_BYTES, StickerMarker},
    wire::{ContentType, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::FilesystemBlobStore;

use crate::sticker_reuse::ReusableScopedSticker;

use super::projection::{
    ScopedMessageAttachmentReference, ScopedMessageContent, ScopedStickerPackItem,
};
use super::{
    ScopedMessagePageRequest, ScopedMessageSent, ScopedProjectionError, ScopedRoomError,
    ScopedRoomUseCases, authoring, governance, index, require_text_channel,
};

impl ScopedRoomUseCases {
    /// Sends one personal or pack sticker's canonical bytes (the caller
    /// imported or read them) as a sticker message in `channel_id`.
    /// `marker.pack_item` names provenance only; the bytes travel in this
    /// message's own attachment.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_sticker(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bytes: Vec<u8>,
        marker: StickerMarker,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.send_sticker_labelled(
            device, blobs, room_id, channel_id, bytes, marker, reply_to, thread, false, now_ms,
        )
        .await
    }

    /// [`Self::send_sticker`] for a sticker forwarded from another chat: the message carries the
    /// payload's even forwarded label (field 32), display only. No reply and no thread.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_forwarded_sticker(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bytes: Vec<u8>,
        marker: StickerMarker,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.send_sticker_labelled(
            device, blobs, room_id, channel_id, bytes, marker, None, None, true, now_ms,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_sticker_labelled(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bytes: Vec<u8>,
        marker: StickerMarker,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        forwarded: bool,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        marker
            .validate()
            .map_err(|_| ScopedRoomError::InvalidSticker)?;
        if bytes.is_empty() || bytes.len() as u64 > STICKER_MAX_BYTES {
            return Err(ScopedRoomError::StickerTooLarge);
        }
        if *blake3::hash(&bytes).as_bytes() != marker.sticker_id {
            return Err(ScopedRoomError::InvalidSticker);
        }
        let (width, height) =
            crate::validate_sticker_bytes(&bytes).map_err(|_| ScopedRoomError::InvalidSticker)?;
        if (width, height) != (marker.width, marker.height) {
            return Err(ScopedRoomError::InvalidSticker);
        }
        let state = governance::state(&self.app, room_id)?;
        require_text_channel(&state, channel_id)?;
        self.ensure_sticker_reuse_index(device, room_id, channel_id, &state)?;
        if self
            .reusable_sticker_reference(device, blobs, room_id, channel_id, &bytes, &state)
            .await?
            .is_some()
        {
            // Review H2: a send by reference makes every check a staged send
            // makes (attach rule, probation, pacing, the writer lane), then
            // looks again, since the rotation hook may have moved the epoch.
            self.prepare_attachment_reference(device, room_id, channel_id, now_ms)?;
            let state = governance::state(&self.app, room_id)?;
            self.ensure_sticker_reuse_index(device, room_id, channel_id, &state)?;
            if let Some(reference) = self
                .reusable_sticker_reference(device, blobs, room_id, channel_id, &bytes, &state)
                .await?
            {
                return self.author_sticker_reference(
                    device, room_id, channel_id, marker, reference, reply_to, thread, forwarded,
                    now_ms,
                );
            }
        }
        let sticker_id = *blake3::hash(&bytes).as_bytes();
        let sent = self
            .send_sticker_bytes(
                device, blobs, room_id, channel_id, bytes, marker, reply_to, thread, forwarded,
                now_ms,
            )
            .await?;
        self.remember_sent_sticker(device, room_id, channel_id, sticker_id, sent.operation_id);
        Ok(sent)
    }

    /// Sends one live item of `room_id`'s Space pack into `channel_id`:
    /// decrypts the pack item, verifies its identity and dimensions, and
    /// authors the per-context copy. The item body's marker names the item
    /// as provenance.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_pack_sticker(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        pack_item: RoomOperationId,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let (bytes, mut marker) = self
            .pack_item_bytes(device, blobs, room_id, pack_item)
            .await?;
        marker.pack_item = Some(pack_item);
        self.send_sticker(
            device, blobs, room_id, channel_id, bytes, marker, reply_to, thread, now_ms,
        )
        .await
    }

    /// Adds `bytes` as one item of `room_id`'s Space sticker pack: enables
    /// the hidden expressions channel when this device may create channels,
    /// refuses the 121st item, and authors the item message with
    /// `pack_item: None` (it is the canonical copy, not a use of another
    /// item).
    #[allow(clippy::too_many_arguments)]
    pub async fn expressions_add_sticker(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        bytes: Vec<u8>,
        mut marker: StickerMarker,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|mask| mask.contains(RoomPermissions::MANAGE_EXPRESSIONS))
        {
            return Err(ScopedRoomError::ExpressionsPermission {
                room_id,
                account_id,
            });
        }
        let channel_id = match self
            .expressions_channel(room_id)
            .map_err(pack_projection_error)?
        {
            Some(channel_id) => channel_id,
            None => {
                if !state
                    .permission_of(account_id)
                    .is_some_and(|mask| mask.contains(RoomPermissions::MANAGE_CHANNELS))
                {
                    return Err(ScopedRoomError::ExpressionsNotEnabled { room_id });
                }
                self.create_expressions_channel(device, room_id, now_ms)?
            }
        };
        let pack = self
            .expression_pack(device, room_id)
            .map_err(pack_projection_error)?;
        let max = hub_core::limits::SPACE_EXPRESSIONS_MAX_ITEMS;
        if pack.len() >= max {
            return Err(ScopedRoomError::ExpressionsFull { max });
        }
        marker.pack_item = None;
        self.send_sticker(
            device, blobs, room_id, channel_id, bytes, marker, None, None, now_ms,
        )
        .await
    }

    /// Removes one item from `room_id`'s Space sticker pack by deleting its
    /// message. The reducer admits the tombstone for the item's author or a
    /// `manage_expressions` holder.
    pub fn expressions_remove_sticker(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        pack_item: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let Some(channel_id) = self
            .expressions_channel(room_id)
            .map_err(pack_projection_error)?
        else {
            return Err(ScopedRoomError::ExpressionsNotEnabled { room_id });
        };
        self.delete_message(device, room_id, channel_id, pack_item, now_ms)
    }

    /// The live items of `room_id`'s Space sticker pack.
    pub fn expressions_pack(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<Vec<ScopedStickerPackItem>, ScopedProjectionError> {
        self.expression_pack(device, room_id)
    }

    /// One pack item's canonical WebP, verified against its marker, for a
    /// picker tile.
    pub async fn expressions_item_bytes(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        pack_item: RoomOperationId,
    ) -> Result<Vec<u8>, ScopedRoomError> {
        self.pack_item_bytes(device, blobs, room_id, pack_item)
            .await
            .map(|(bytes, _)| bytes)
    }

    /// Reads and verifies one pack item's canonical WebP and marker.
    pub(super) async fn pack_item_bytes(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        pack_item: RoomOperationId,
    ) -> Result<(Vec<u8>, StickerMarker), ScopedRoomError> {
        let Some(channel_id) = self
            .expressions_channel(room_id)
            .map_err(pack_projection_error)?
        else {
            return Err(ScopedRoomError::ExpressionsNotEnabled { room_id });
        };
        self.sticker_message_bytes(device, blobs, room_id, channel_id, pack_item)
            .await
    }

    /// The marker and the one attachment of the sticker message
    /// `create_operation_id` of `channel_id`, for a fetch before its bytes
    /// are read: a message with no valid marker, other than one attachment,
    /// an invalid one the shared sticker store does not already hold, or one
    /// over [`STICKER_MAX_BYTES`] is
    /// [`ScopedRoomError::ExpressionsUnavailable`], so it is never fetched.
    pub fn sticker_message_attachment(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<(StickerMarker, ScopedMessageAttachmentReference), ScopedRoomError> {
        let view = self
            .scoped_message_view(device, room_id, channel_id, create_operation_id)
            .map_err(pack_projection_error)?
            .ok_or(ScopedRoomError::ExpressionsUnavailable)?;
        let ScopedMessageContent::Available {
            sticker: Some(marker),
            attachments,
            ..
        } = view.content
        else {
            return Err(ScopedRoomError::ExpressionsUnavailable);
        };
        let [attachment] = attachments.as_slice() else {
            return Err(ScopedRoomError::ExpressionsUnavailable);
        };
        let locally_held = crate::local_sticker_bytes(&self.app, &marker.sticker_id).is_some();
        if marker.validate().is_err()
            || (attachment.state == super::ScopedAttachmentState::Invalid && !locally_held)
            || attachment.plaintext_bytes > STICKER_MAX_BYTES
        {
            return Err(ScopedRoomError::ExpressionsUnavailable);
        }
        Ok((*marker, attachment.clone()))
    }

    /// The canonical WebP and marker of the sticker message
    /// `create_operation_id` of `channel_id`. The account's shared sticker
    /// store answers first, so an installed pack, a personal sticker or an
    /// earlier chat's copy renders without this message's attachment.
    /// Otherwise its bytes must hash to the marker's id and decode to the
    /// marker's dimensions (review H2: every reader checks what the marker
    /// claims); anything else is [`ScopedRoomError::ExpressionsUnavailable`]
    /// and the row shows the ordinary attachment. A checked received copy
    /// joins the shared store and its ciphertext stays, so this member can
    /// still serve the attachment to later members.
    pub async fn sticker_message_bytes(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<(Vec<u8>, StickerMarker), ScopedRoomError> {
        let (marker, attachment) =
            self.sticker_message_attachment(device, room_id, channel_id, create_operation_id)?;
        if let Some(bytes) = crate::local_sticker_bytes(&self.app, &marker.sticker_id)
            && sticker_bytes_match_marker(&bytes, &marker)
        {
            return Ok((bytes, marker));
        }
        let bytes = self
            .preview_scoped_attachment(
                device,
                blobs,
                room_id,
                channel_id,
                attachment.origin_operation_id,
                STICKER_MAX_BYTES,
            )
            .await?;
        if !sticker_bytes_match_marker(&bytes, &marker) {
            return Err(ScopedRoomError::ExpressionsUnavailable);
        }
        if let Err(error) = crate::sticker_store::store_space_sticker(&self.app, &bytes) {
            tracing::warn!(?error, "a checked Space sticker was not kept locally");
        }
        Ok((bytes, marker))
    }

    /// Builds the channel's current-epoch sticker index from every message
    /// once, so later sends look a sticker up instead of scanning pages.
    fn ensure_sticker_reuse_index(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &hub_room::GovernanceState,
    ) -> Result<(), ScopedRoomError> {
        let Some(current) = state
            .channel_key_epoch(channel_id)
            .map(|epoch| epoch.epoch_id)
        else {
            return Ok(());
        };
        let epoch_id = *current.as_bytes();
        if !self
            .app
            .scoped_sticker_reuse
            .needs_load(room_id, channel_id, epoch_id)
        {
            return Ok(());
        }
        let entries = self.load_sticker_reuse_index(device, room_id, channel_id, current)?;
        self.app
            .scoped_sticker_reuse
            .install(room_id, channel_id, epoch_id, entries);
        Ok(())
    }

    fn load_sticker_reuse_index(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        current: hub_core::ids::ChannelKeyEpochId,
    ) -> Result<std::collections::BTreeMap<[u8; 32], ReusableScopedSticker>, ScopedRoomError> {
        let local_account = self.local_account_id()?;
        let mut entries = std::collections::BTreeMap::new();
        let mut before = None;
        loop {
            let page = self
                .messages(
                    device,
                    room_id,
                    channel_id,
                    ScopedMessagePageRequest { before, limit: 100 },
                )
                .map_err(pack_projection_error)?;
            for message in &page.messages {
                if message.author_account_id != local_account {
                    continue;
                }
                let ScopedMessageContent::Available {
                    sticker: Some(marker),
                    attachments,
                    ..
                } = &message.content
                else {
                    continue;
                };
                let [attachment] = attachments.as_slice() else {
                    continue;
                };
                if attachment.state != super::ScopedAttachmentState::Available
                    || attachment.origin_account_id != Some(local_account)
                {
                    continue;
                }
                let Some(origin) =
                    index::attachment_origin(self.app.store(), attachment.origin_operation_id)?
                else {
                    continue;
                };
                let Ok(publication) = decode_scoped_channel_publication(&origin) else {
                    continue;
                };
                if publication.kind != ChannelPublicationKind::ATTACHMENT
                    || publication.epoch_id != current
                {
                    continue;
                }
                if let Some(reference) = sticker_reference(attachment) {
                    entries.insert(marker.sticker_id, ReusableScopedSticker { reference });
                }
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            before = Some(next);
        }
        Ok(entries)
    }

    /// A live sticker message of `channel_id` the local account itself
    /// authored, with an attachment origin the local account authored too,
    /// that binds the channel's current epoch and decrypts here to exactly
    /// `bytes`: sending the same sticker again in this context reuses that
    /// exact attachment instead of encrypting a second copy. Another
    /// member's message is never reused (review H2): its marker is only its
    /// author's claim.
    async fn reusable_sticker_reference(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bytes: &[u8],
        state: &hub_room::GovernanceState,
    ) -> Result<Option<ChannelMessageAttachmentReference>, ScopedRoomError> {
        let Some(current) = state
            .channel_key_epoch(channel_id)
            .map(|epoch| epoch.epoch_id)
        else {
            return Ok(None);
        };
        let epoch_id = *current.as_bytes();
        let sticker_id = *blake3::hash(bytes).as_bytes();
        let Some(candidate) =
            self.app
                .scoped_sticker_reuse
                .get(room_id, channel_id, epoch_id, &sticker_id)
        else {
            return Ok(None);
        };
        let held = self
            .preview_scoped_attachment(
                device,
                blobs,
                room_id,
                channel_id,
                candidate.reference.origin_operation_id,
                STICKER_MAX_BYTES,
            )
            .await;
        if !held.is_ok_and(|held| held == bytes) {
            self.app
                .scoped_sticker_reuse
                .remove(room_id, channel_id, epoch_id, &sticker_id);
            return Ok(None);
        }
        Ok(Some(candidate.reference))
    }

    /// Records the attachment a just-sent sticker message references, under
    /// the epoch its origin publication binds.
    fn remember_sent_sticker(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        sticker_id: [u8; 32],
        operation_id: RoomOperationId,
    ) {
        let Ok((_, attachment)) =
            self.sticker_message_attachment(device, room_id, channel_id, operation_id)
        else {
            return;
        };
        let Ok(Some(origin)) =
            index::attachment_origin(self.app.store(), attachment.origin_operation_id)
        else {
            return;
        };
        let Ok(publication) = decode_scoped_channel_publication(&origin) else {
            return;
        };
        if publication.kind != ChannelPublicationKind::ATTACHMENT {
            return;
        }
        let Some(reference) = sticker_reference(&attachment) else {
            return;
        };
        self.app.scoped_sticker_reuse.remember(
            room_id,
            channel_id,
            *publication.epoch_id.as_bytes(),
            sticker_id,
            ReusableScopedSticker { reference },
        );
    }

    /// Authors one sticker message from an attachment reference this context
    /// already holds, without encrypting another copy.
    #[allow(clippy::too_many_arguments)]
    fn author_sticker_reference(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        marker: StickerMarker,
        reference: ChannelMessageAttachmentReference,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        forwarded: bool,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let payload = ChannelMessagePayload {
            version: WireVersion::new(),
            text: None,
            attachments: BoundedVec::new(vec![reference])?,
            ext: ChannelMessagePayloadExt {
                sticker: Some(marker),
                thread: thread.map(Some),
                forwarded: forwarded.then_some(()),
                ..Default::default()
            },
        };
        self.author_message(
            device, room_id, channel_id, "", payload, reply_to, None, now_ms, false, None,
        )
    }
}

/// Whether `bytes` are exactly the canonical sticker `marker` names.
fn sticker_bytes_match_marker(bytes: &[u8], marker: &StickerMarker) -> bool {
    *blake3::hash(bytes).as_bytes() == marker.sticker_id
        && crate::validate_sticker_bytes(bytes).ok() == Some((marker.width, marker.height))
}

/// The channel payload reference for one projected sticker attachment.
fn sticker_reference(
    attachment: &ScopedMessageAttachmentReference,
) -> Option<ChannelMessageAttachmentReference> {
    let file_name = ContentFileName::new(attachment.file_name.clone()).ok()?;
    let media_type = ContentType::new(attachment.media_type.clone()).ok()?;
    Some(ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: attachment.origin_operation_id,
        content_id: attachment.content_id,
        ciphertext_blob_hash: attachment.ciphertext_blob_hash,
        ciphertext_bytes: attachment.ciphertext_bytes,
        plaintext_bytes: attachment.plaintext_bytes,
        file_name,
        media_type,
        ext: Default::default(),
    })
}

/// A pack listing's projection failure as the authoring error a caller can
/// act on: a room refusal stays itself, anything else means the pack could
/// not be read here.
fn pack_projection_error(error: ScopedProjectionError) -> ScopedRoomError {
    match error {
        ScopedProjectionError::Room(error) => error,
        _ => ScopedRoomError::ExpressionsUnavailable,
    }
}
