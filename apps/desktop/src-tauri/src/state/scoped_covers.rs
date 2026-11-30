//! Channel covers and the Space banner (2026-11-29 covers): the desktop
//! surface of `hub_app`'s `ScopedRoomUseCases::{set_cover, clear_cover,
//! cover_image}` and the fetcher's `fetch_scoped_cover`, in the Space
//! avatar's own shape (`super::scoped_space_settings`): the same image and
//! fetch responses, the same locks and the same error mapping.

use std::sync::{Arc, atomic::Ordering};

use hub_app::ScopedSpaceAvatarFetchError;
use hub_core::{ids::RoomId, limits::ROOM_COVER_FOCAL_MAX};
use hub_crypto::CoverSlot;

use crate::network::DesktopScopedSpaceAvatarFetchNetworkError;

use super::scoped_space_settings::{
    ScopedFetchSpaceAvatarResponse, ScopedOperationResponse, ScopedSpaceAvatarImageResponse,
    decode_scoped_space_avatar, map_scoped_space_avatar_fetch_network_error,
    scoped_space_avatar_image_dto,
};
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_room_error, parse_scoped_channel_id, parse_scoped_room_id,
    scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, now_ms};

/// The Space and slot a command names: the banner without a channel, a
/// channel's cover with one.
fn parse_slot(
    space_id: &str,
    channel_id: Option<&str>,
) -> Result<(RoomId, CoverSlot), DesktopStateError> {
    let room_id = parse_scoped_room_id(space_id)?;
    let slot = match channel_id {
        None => CoverSlot::SpaceBanner,
        Some(channel_id) => CoverSlot::Channel(parse_scoped_channel_id(channel_id)?),
    };
    Ok((room_id, slot))
}

fn parse_focal(value: u8) -> Result<u8, DesktopStateError> {
    if value > ROOM_COVER_FOCAL_MAX {
        return Err(scoped_invalid_input());
    }
    Ok(value)
}

impl DesktopState {
    /// Sets the banner (`channel_id: None`) or a channel's cover: a new image
    /// (`image_base64`, bounded like the avatar's input) or `None` to move
    /// only the focal point. The order of locks is `scoped_set_space_avatar`'s.
    pub async fn scoped_set_cover(
        &self,
        space_id: String,
        channel_id: Option<String>,
        image_base64: Option<String>,
        focal_x: u8,
        focal_y: u8,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let (room_id, slot) = parse_slot(&space_id, channel_id.as_deref())?;
        let (focal_x, focal_y) = (parse_focal(focal_x)?, parse_focal(focal_y)?);
        let bytes = image_base64
            .as_deref()
            .map(decode_scoped_space_avatar)
            .transpose()?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let staging_directory = self.scoped_content_staging_directory()?;
        let now = now_ms()?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let result = self
            .app
            .scoped_rooms()
            .set_cover(
                device.signing_device(),
                &blobs,
                room_id,
                slot,
                bytes,
                focal_x,
                focal_y,
                &staging_directory,
                now,
            )
            .await;
        device.lock();
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Clears the banner or a channel's cover.
    pub async fn scoped_clear_cover(
        &self,
        space_id: String,
        channel_id: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let (room_id, slot) = parse_slot(&space_id, channel_id.as_deref())?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result =
            self.app
                .scoped_rooms()
                .clear_cover(device.signing_device(), room_id, slot, now);
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Reads the banner's or a channel cover's verified image; `image: None`
    /// for none. One not fetched yet is an error, as for the avatar: fetch
    /// it and retry.
    pub async fn scoped_cover_image(
        &self,
        space_id: String,
        channel_id: Option<String>,
    ) -> Result<ScopedSpaceAvatarImageResponse, DesktopStateError> {
        let (room_id, slot) = parse_slot(&space_id, channel_id.as_deref())?;
        // `content_blobs` before `operations`, as in `scoped_space_avatar_image`.
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let image = self
            .app
            .scoped_rooms()
            .cover_image(&blobs, room_id, slot)
            .await
            .map_err(map_scoped_room_error)?;
        Ok(ScopedSpaceAvatarImageResponse {
            image: image.map(scoped_space_avatar_image_dto),
        })
    }

    /// Fetches the banner's or a channel cover's ciphertext from a peer, as
    /// `scoped_fetch_space_avatar` fetches the avatar's (the same locks,
    /// slot and shutdown handling; "already here" is `fetched: true`).
    pub async fn scoped_fetch_cover(
        &self,
        space_id: String,
        channel_id: Option<String>,
    ) -> Result<ScopedFetchSpaceAvatarResponse, DesktopStateError> {
        let (room_id, slot) = parse_slot(&space_id, channel_id.as_deref())?;
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| map_scoped_space_avatar_fetch_network_error(error.into()))?;
        let fetcher = network
            .attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
            .map_err(map_scoped_space_avatar_fetch_network_error)?;
        drop(network);
        let fetched = self
            .until_shutdown(fetcher.fetch_scoped_cover(room_id, slot))
            .await;
        let Some(result) = fetched else {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        };
        match result {
            Ok(()) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => {
                Ok(ScopedFetchSpaceAvatarResponse { fetched: true })
            }
            Err(other) => Err(map_scoped_space_avatar_fetch_network_error(other.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focal_point_past_100_and_a_bad_id_are_refused_before_anything_runs() {
        assert!(parse_focal(100).is_ok());
        assert!(parse_focal(101).is_err());
        assert!(parse_slot("not-an-id", None).is_err());
        let space = "11".repeat(32);
        assert_eq!(
            parse_slot(&space, None).expect("banner").1,
            CoverSlot::SpaceBanner
        );
        assert!(matches!(
            parse_slot(&space, Some(&"22".repeat(32))).expect("cover").1,
            CoverSlot::Channel(_)
        ));
        assert!(parse_slot(&space, Some("zz")).is_err());
    }
}
