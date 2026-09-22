//! Opening a channel to every current Space member (ADR 0055 plan slice
//! S7b1a).
//!
//! [`super::join`] grants a joining member every channel that exists when
//! they join, but [`ScopedRoomUseCases::create_channel`] grants only its own
//! author, so a channel created after anyone joined stayed invisible to
//! them for good. Every channel is open to every member in this MVP (there
//! are no private channels yet), so whoever creates a channel follows
//! `create_channel` with [`ScopedRoomUseCases::grant_channel_access_to_members`].
//! That keeps `create_channel`'s own contract -- and every test built on
//! it -- unchanged.

use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedRejectReason;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring};

impl ScopedRoomUseCases {
    /// Grants `channel_id` to every current Space member who holds no
    /// `CHANNEL_ACCESS_GRANTED` for it yet, sealing the channel's epoch keys
    /// to each one's devices exactly as [`Self::grant_channel_access`] does
    /// (`include_history: true`), and returns the grants it authored --
    /// empty when everyone already had access. Needs `manage_channels`,
    /// like every channel grant, so in this slice only the owner's devices
    /// can call it.
    ///
    /// A member granted concurrently -- a join whose own grant loop landed
    /// between this call's read and its write -- is skipped rather than
    /// failing the whole call on `ChannelAccessAlreadyGranted`: the goal is
    /// "every member can read this channel", and that member already can.
    pub fn grant_channel_access_to_members(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        let store = self.app.store();
        let state = authoring::fetch_state(
            store,
            room_id,
            &[
                authoring::space_scope(room_id),
                authoring::channel_scope(room_id, channel_id),
            ],
        )?;
        let mut ungranted = Vec::new();
        for account_id in authoring::space_member_accounts(store, room_id)? {
            if state.channel_access_grant(channel_id, account_id).is_some() {
                continue;
            }
            if let Some(membership_operation_id) = state.membership(account_id) {
                ungranted.push((account_id, membership_operation_id));
            }
        }

        let mut granted = Vec::with_capacity(ungranted.len());
        for (account_id, membership_operation_id) in ungranted {
            match self.grant_channel_access(
                device,
                room_id,
                channel_id,
                account_id,
                membership_operation_id,
                true,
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
