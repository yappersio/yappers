//! Yapps compaction, the state side (review 6.1 C): publish the app's exported state as an
//! attachment message in the app room, then pin the same bundle in the next epoch with a carry
//! naming that message. Every member then starts the new epoch from the same bytes.

use hub_core::ids::{RoomChannelId, RoomId};

use super::{DesktopState, DesktopStateError};

impl DesktopState {
    /// [`Self::webxdc_compact_room`] for the Space and channel ids as the UI and the swarm
    /// probe name them.
    #[cfg_attr(not(feature = "swarm-hooks"), allow(dead_code))]
    pub(crate) async fn webxdc_compact_room_by_ids(
        &self,
        space_id: &str,
        channel_id: &str,
        state: Vec<u8>,
    ) -> Result<String, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(space_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(channel_id)?;
        self.webxdc_compact_room(room_id, channel_id, state).await
    }

    /// Compacts the app room `channel_id` of `room_id` to `state`, the bytes the app's
    /// `exportState()` returned. Refused before anything is published without `install_app`,
    /// without a current pin, in a mode this build does not run, or for a state over the carry
    /// cap. Returns the new pin's id.
    pub(crate) async fn webxdc_compact_room(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: Vec<u8>,
    ) -> Result<String, DesktopStateError> {
        let scoped = self.app.scoped_rooms();
        if !scoped
            .can_install_app(room_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
        {
            return Err(super::scoped_spaces::map_scoped_room_error(
                hub_app::ScopedRoomError::Rejected(
                    hub_app::ScopedRejectReason::InstallAppPermissionDenied,
                ),
            ));
        }
        if state.is_empty() || state.len() as u64 > hub_core::webxdc_records::APP_CARRY_MAX_BYTES {
            return Err(DesktopStateError::Webxdc("webxdc_compact_too_large"));
        }
        let pin = scoped
            .channel_app_pin(room_id, channel_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        // Only a room this build runs has a state it exported.
        if !pin.mode.is_supported() {
            return Err(DesktopStateError::Webxdc("webxdc_needs_newer_app"));
        }
        let bundle_message = pin
            .bundle_message
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        let carry = hub_app::AppCarryRequest {
            message: hub_core::ids::RoomOperationId::from_bytes([0; 32]),
            hash: *blake3::hash(&state).as_bytes(),
            size: state.len() as u64,
        };
        let published = self
            .scoped_send_app(
                &super::encode_id(room_id.as_bytes()),
                &super::encode_id(channel_id.as_bytes()),
                "yapp-state.json".to_owned(),
                state,
                None,
            )
            .await?;
        let request = hub_app::ChannelAppPinRequest {
            bundle_hash: pin.bundle_hash,
            bundle_message,
            size: pin.size,
            name: pin.name,
            icon_hash: pin.icon_hash,
            reset_state: false,
            carry: Some(hub_app::AppCarryRequest {
                message: super::scoped_spaces::parse_scoped_operation_id(&published.operation_id)?,
                ..carry
            }),
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let result = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .set_channel_app(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    &request,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .map(|operation| super::encode_id(operation.as_bytes()))
                .map_err(super::scoped_spaces::map_scoped_room_error)
        });
        device.lock();
        result
    }
}
