//! Test-only helper that grants a private channel to every current Space
//! member, one member at a time (ADR 0055 plan slice S7b1a).
//!
//! Since ADR 0055 plan slice S34d, [`ScopedRoomUseCases::create_channel`]
//! founds an open channel, whose grant to everyone already gives every
//! current and future member access, so
//! [`ScopedRoomUseCases::grant_channel_access_to_members`] finds nobody to
//! grant there; it grants only the members a private channel leaves out.
//! The desktop no longer calls it -- only `epoch_rotation_tests` and
//! `projection_tests` do, to catch a private channel up on a member it was
//! founded without -- so this whole module is compiled only under
//! `#[cfg(test)]` (see `scoped_room/mod.rs`'s own
//! `#[cfg(test)] mod channel_members;`).

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedRejectReason;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring};

impl ScopedRoomUseCases {
    /// Grants `channel_id` read-write to every current Space member who
    /// cannot read it yet, one member grant each under its current
    /// membership incarnation, sealing the channel's current epoch key to
    /// each one's devices exactly as [`Self::grant_channel_access`] does,
    /// and returns the grants it authored -- empty when everyone already
    /// reads the channel, as in every open channel. Needs `manage_channels`
    /// and access to the channel, like every channel grant.
    ///
    /// A member granted concurrently -- one whose grant landed between this
    /// call's read and its write -- is skipped rather than failing the whole
    /// call on `ChannelAccessAlreadyGranted`: the goal is "every member can
    /// read this channel", and that member already can.
    pub fn grant_channel_access_to_members(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let state = authoring::fetch_state(
            &self.app,
            room_id,
            &[
                authoring::space_scope(room_id),
                authoring::channel_scope(room_id, channel_id),
            ],
        )?;
        let ungranted: Vec<(AccountId, RoomOperationId)> = state
            .members()
            .filter(|(member, _)| state.channel_access(*member, channel_id).is_none())
            .collect();

        let mut granted = Vec::with_capacity(ungranted.len());
        for (account_id, membership_operation_id) in ungranted {
            let grantee = RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            };
            match self.grant_channel_access(
                device,
                room_id,
                channel_id,
                grantee,
                RoomChannelAccessMode::READ_WRITE,
                now_ms,
            ) {
                Ok(operation_id) => granted.push(operation_id),
                Err(ScopedRoomError::Rejected(ScopedRejectReason::ChannelAccessAlreadyGranted)) => {
                }
                Err(error) => return Err(error),
            }
        }
        Ok(granted)
    }
}
