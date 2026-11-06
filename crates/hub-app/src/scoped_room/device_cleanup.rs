//! ADR 0062: the cleanup a device removal may offer -- every Space and group message the
//! removed device wrote in a recent window, deleted by an active device of the same account
//! through the ordinary delete ([`ScopedRoomUseCases::delete_message`]). Deleting a message
//! is decided by its author's account, never its device, so no new authority rule exists for
//! it, and each message costs exactly one tombstone.

use hub_core::ids::{DeviceId, RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

use super::{ScopedRoomError, ScopedRoomUseCases, governance, index, projection};

/// One message a removed device wrote that the cleanup deletes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedDeviceMessage {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub create_operation_id: RoomOperationId,
}

impl ScopedRoomUseCases {
    /// Every message `device_id` at `device_generation`, a device of the local account, signed
    /// at or after `since_ms` that this device shows undeleted, in every Space and group the
    /// account is in. Reads each channel's timeline from `since_ms` only.
    pub fn device_messages_since(
        &self,
        device_id: DeviceId,
        device_generation: u32,
        since_ms: u64,
    ) -> Result<Vec<ScopedDeviceMessage>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let mut messages = Vec::new();
        for room_id in self.app.store().room_scoped_known_rooms()? {
            let Ok(state) = governance::state(&self.app, room_id) else {
                continue;
            };
            if !state.is_member(account_id) {
                continue;
            }
            for channel_id in projection::known_channel_ids(&self.app, room_id)? {
                let creates = index::device_creates_since(
                    &self.app,
                    room_id,
                    channel_id,
                    account_id,
                    (device_id, device_generation),
                    since_ms,
                )?;
                messages.extend(creates.into_iter().map(|create_operation_id| {
                    ScopedDeviceMessage {
                        room_id,
                        channel_id,
                        create_operation_id,
                    }
                }));
            }
        }
        Ok(messages)
    }

    /// Deletes each of `messages` as `device` through the ordinary delete, one tombstone per
    /// message; one that cannot be deleted any more -- deleted meanwhile, or its channel gone --
    /// is skipped and logged. Returns how many were deleted.
    pub fn delete_device_messages(
        &self,
        device: &DeviceKeyBundle,
        messages: &[ScopedDeviceMessage],
        now_ms: u64,
    ) -> usize {
        let mut deleted = 0;
        for message in messages {
            match self.delete_message(
                device,
                message.room_id,
                message.channel_id,
                message.create_operation_id,
                now_ms,
            ) {
                Ok(_) => deleted += 1,
                Err(error) => tracing::warn!(
                    room = ?message.room_id,
                    message = ?message.create_operation_id,
                    ?error,
                    "device cleanup: deleting a removed device's message failed"
                ),
            }
        }
        deleted
    }
}
