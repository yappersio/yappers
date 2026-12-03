//! Yapps compaction, the reader (review 6.1 C, contract 4.1 and 4.2).
//!
//! A pin with `carry` (app room) or an instance message with `app_carry` (group or Space text
//! channel) starts its instance from a state blob: an attachment of the named message. Until
//! the blob is here the instance exists and reports `waiting_for_state`, and nothing else is
//! delivered (`sync_channel_app` returns at once). [`ScopedRoomUseCases::load_channel_app_carry`]
//! fetches it like the bundle, checks its size (at most 8 MiB) and BLAKE3, and inserts it as
//! the instance's first update: authored by the pin's author and the device that signed the
//! pin (or the message's sender and device), author sequence 0, flagged `carry`. Every member
//! starts from the same bytes. Yappers never parses the blob beyond its size and hash.

use hub_core::{
    channel_message_payload::ChannelMessageAttachmentReference,
    ids::{RoomChannelId, RoomId, RoomOperationId},
    webxdc_records::APP_CARRY_MAX_BYTES,
};
use hub_crypto::{DeviceKeyBundle, WebxdcStorageKey};
use hub_net::FilesystemBlobStore;
use hub_store::{WebxdcCarrySource, WebxdcInstance, WebxdcPlace};

use super::projection::MessageBodyRead;
use super::{ScopedRoomError, ScopedRoomUseCases};

/// Where an instance's carried state is to be found, as [`ScopedRoomUseCases::channel_app_carry_files`]
/// reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelAppCarryFiles {
    /// The instance has no carry, or its carry is applied.
    Ready,
    /// The message the carry names is not here, deleted, or not opened yet.
    Waiting,
    /// The carry is one of these files of message `message` in `channel_id` of `room_id`.
    Files {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: RoomOperationId,
        files: Vec<ChannelMessageAttachmentReference>,
    },
}

impl ScopedRoomUseCases {
    /// The files `record`'s carried state is to come from (see the module doc): a host
    /// fetches them like the bundle when they are not on this device yet
    /// ([`Self::load_channel_app_carry`] reads only local blobs).
    pub fn channel_app_carry_files(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
    ) -> Result<ChannelAppCarryFiles, ScopedRoomError> {
        let webxdc = self.app.store().webxdc_state();
        let Some(held) = webxdc.instance(record.account, &record.instance)? else {
            return Err(ScopedRoomError::AppInstanceNotFound);
        };
        let Some(carry) = held.mode.carry.filter(|carry| !carry.applied) else {
            return Ok(ChannelAppCarryFiles::Ready);
        };
        if carry.size > APP_CARRY_MAX_BYTES {
            return Err(ScopedRoomError::AppBundleTooLarge);
        }
        let (room_id, channel_id, message) = match (held.place, carry.source) {
            (
                WebxdcPlace::Channel {
                    room_id,
                    channel_id,
                    create_operation_id,
                    ..
                },
                WebxdcCarrySource::Attachment { .. },
            ) => (room_id, channel_id, create_operation_id),
            (
                WebxdcPlace::AppRoom {
                    room_id,
                    channel_id,
                    ..
                },
                WebxdcCarrySource::Message { message },
            ) => (room_id, channel_id, message),
            _ => return Err(ScopedRoomError::AppInstanceNotFound),
        };
        let Some(resolved) = self.resolve_message(room_id, channel_id, message)? else {
            return Ok(ChannelAppCarryFiles::Waiting);
        };
        if resolved.deleted {
            return Ok(ChannelAppCarryFiles::Waiting);
        }
        let MessageBodyRead::Opened(body) =
            self.open_message_body(device, room_id, channel_id, &resolved.create)?
        else {
            return Ok(ChannelAppCarryFiles::Waiting);
        };
        let files = body
            .payload
            .attachments
            .as_slice()
            .iter()
            .filter(|file| match carry.source {
                WebxdcCarrySource::Attachment { content_id } => file.content_id == content_id,
                WebxdcCarrySource::Message { .. } => true,
            })
            .cloned()
            .collect();
        Ok(ChannelAppCarryFiles::Files {
            room_id,
            channel_id,
            message,
            files,
        })
    }

    /// Fetches and applies `record`'s carried state when it waits for one (see the module
    /// doc). Returns whether the instance is ready: it has no carry, or its carry is applied.
    /// A blob not downloaded yet is [`ScopedRoomError::AppBundleNotDownloaded`], like a
    /// bundle; one whose size or hash differs is [`ScopedRoomError::AppBundleMismatch`].
    pub async fn load_channel_app_carry(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        record: &WebxdcInstance,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let (room_id, channel_id, candidates) =
            match self.channel_app_carry_files(device, record)? {
                ChannelAppCarryFiles::Ready => return Ok(true),
                ChannelAppCarryFiles::Waiting => return Ok(false),
                ChannelAppCarryFiles::Files {
                    room_id,
                    channel_id,
                    files,
                    ..
                } => (room_id, channel_id, files),
            };
        let webxdc = self.app.store().webxdc_state();
        let Some(carry) = webxdc
            .instance(record.account, &record.instance)?
            .and_then(|held| held.mode.carry)
        else {
            return Ok(true);
        };
        // The stored file size includes its container's framing: the blob's own size and
        // hash are checked on the bytes read.
        for file in candidates {
            let bytes = match self
                .preview_scoped_attachment(
                    device,
                    blobs,
                    room_id,
                    channel_id,
                    file.origin_operation_id,
                    APP_CARRY_MAX_BYTES,
                )
                .await
            {
                Err(ScopedRoomError::BlobStore(_)) => {
                    return Err(ScopedRoomError::AppBundleNotDownloaded);
                }
                result => result?,
            };
            if bytes.len() as u64 != carry.size || *blake3::hash(&bytes).as_bytes() != carry.hash {
                continue;
            }
            webxdc.apply_carry(
                &WebxdcStorageKey::for_device(device),
                record.account,
                &record.instance,
                bytes,
                now_ms,
            )?;
            self.app
                .publish_webxdc_update(record.account, &record.instance);
            return Ok(true);
        }
        Err(ScopedRoomError::AppBundleMismatch)
    }
}
