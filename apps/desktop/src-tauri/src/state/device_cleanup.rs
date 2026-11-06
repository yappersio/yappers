//! ADR 0062: the cleanup a device removal offers -- every message the removed device wrote in
//! the last hour, day or week, deleted for everyone in Spaces, groups and DMs through the
//! ordinary deletes, one per message.

use hub_app::ScopedDeviceMessage;
use hub_core::ids::{AccountId, DeliveryId};

use super::{
    DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms,
    scoped_spaces::{map_scoped_room_error, scoped_stale_binding},
};

/// The windows the removal dialog offers: one hour, one day and one week.
const CLEANUP_WINDOWS_MS: [u64; 3] = [3_600_000, 86_400_000, 604_800_000];

/// How many deletes go out before the cleanup pauses, and for how long.
const CLEANUP_BATCH: usize = 25;
const CLEANUP_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

type DeviceMessages = (Vec<ScopedDeviceMessage>, Vec<(AccountId, DeliveryId)>);

impl DesktopState {
    /// How many messages the device `device_id` at `device_generation` wrote in the last
    /// `window_ms` that this device shows: what the removal's cleanup deletes.
    pub async fn count_device_messages(
        &self,
        device_id: String,
        device_generation: u32,
        window_ms: u64,
    ) -> Result<u32, DesktopStateError> {
        let (spaces, dms) = self
            .device_messages(&device_id, device_generation, window_ms)
            .await?;
        Ok(u32::try_from(spaces.len() + dms.len()).unwrap_or(u32::MAX))
    }

    /// Deletes for everyone every message the device `device_id` at `device_generation` wrote
    /// in the last `window_ms` that this device shows, each through its ordinary delete; one
    /// that fails is logged and skipped. Returns how many were deleted.
    pub async fn delete_device_messages(
        &self,
        device_id: String,
        device_generation: u32,
        window_ms: u64,
    ) -> Result<u32, DesktopStateError> {
        let (spaces, dms) = self
            .device_messages(&device_id, device_generation, window_ms)
            .await?;
        let mut deleted = 0_usize;
        if !spaces.is_empty() {
            let device = self
                .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
                .await?;
            // F4: paced batches, so a week of messages never floods the device or the network.
            for batch in spaces.chunks(CLEANUP_BATCH) {
                let now = now_ms()?;
                deleted += hub_app::run_store_work(|| {
                    self.app.scoped_rooms().delete_device_messages(
                        device.signing_device(),
                        batch,
                        now,
                    )
                });
                tokio::time::sleep(CLEANUP_PAUSE).await;
            }
        }
        for (index, (peer, delivery)) in dms.into_iter().enumerate() {
            if index > 0 && index % CLEANUP_BATCH == 0 {
                tokio::time::sleep(CLEANUP_PAUSE).await;
            }
            match self
                .delete_direct_message(encode_id(peer.as_bytes()), encode_id(delivery.as_bytes()))
                .await
            {
                Ok(_) => deleted += 1,
                Err(error) => tracing::warn!(
                    ?error,
                    "device cleanup: deleting a removed device's DM failed"
                ),
            }
        }
        Ok(u32::try_from(deleted).unwrap_or(u32::MAX))
    }

    async fn device_messages(
        &self,
        device_id: &str,
        device_generation: u32,
        window_ms: u64,
    ) -> Result<DeviceMessages, DesktopStateError> {
        if !CLEANUP_WINDOWS_MS.contains(&window_ms) {
            return Err(DesktopStateError::InvalidSendRequest);
        }
        let device_id = super::device::parse_device_id(device_id)?;
        let since_ms = now_ms()?.saturating_sub(window_ms);
        let local_account = {
            let _operation = self.operations.lock().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            identity.account_id()
        };
        let spaces = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .device_messages_since(device_id, device_generation, since_ms)
        })
        .map_err(map_scoped_room_error)?;
        let dms = self
            .app
            .message_history()
            .device_messages_since(local_account, device_id, device_generation, since_ms)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        Ok((spaces, dms))
    }
}
