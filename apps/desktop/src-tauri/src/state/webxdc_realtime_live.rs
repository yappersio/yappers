//! Yapps realtime in a group or Space text channel: the desktop side of the
//! third carrier (`hub_app`'s `ScopedRoomUseCases::join_app_live`). The
//! channel's live session rides the room's sync sessions, so a device in a
//! voice call joins it too and no capacity applies. Joining unlocks the
//! device to sign; sending checks the chat lock first and leaves under it.

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    webxdc::WebxdcInstanceId,
};

use super::{
    DesktopState, DesktopStateError,
    webxdc::{RealtimeCarrier, RealtimeJoined, RealtimeRefusal, webxdc_lock_target},
};

impl DesktopState {
    /// Joins the live session of `instance`, a channel app of `room_id`'s
    /// `channel_id`. The caller checked the app lock, the chat lock and the
    /// account.
    pub(crate) async fn webxdc_channel_realtime_join(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
    ) -> Result<RealtimeJoined, RealtimeRefusal> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| RealtimeRefusal::Unavailable)?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(RealtimeRefusal::Unavailable);
        }
        let device = device.into_shared_signing_device();
        self.app
            .scoped_rooms()
            .join_app_live(&device, room_id, channel_id, instance)
            .map(|channel| RealtimeJoined {
                carrier: RealtimeCarrier::Channel,
                frames: channel.frames,
            })
            .map_err(|_| RealtimeRefusal::Unavailable)
    }

    /// Sends one frame in the joined text channel live session. Refused under
    /// either lock, which leaves the session; a frame over budget or from an
    /// account that may not send there is dropped.
    pub(crate) fn webxdc_channel_realtime_send(
        &self,
        account: AccountId,
        instance: WebxdcInstanceId,
        frame: Vec<u8>,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(super::map_webxdc_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        if self.chat_lock_blocks(webxdc_lock_target(&record)) {
            self.app.scoped_rooms().leave_app_live(instance);
            return Err(DesktopStateError::Webxdc("chat_locked"));
        }
        self.app
            .scoped_rooms()
            .send_app_live(instance, frame)
            .map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group or Space text channel's Yapp joins the third carrier: its live
    /// session runs, a frame goes out, and leaving ends it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_channel_instance_joins_the_live_carrier() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        let space = serde_json::to_value(
            state
                .scoped_create_space("Live Space".to_owned())
                .await
                .unwrap(),
        )
        .unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = serde_json::to_value(
            state
                .scoped_create_channel(
                    space.clone(),
                    "general".to_owned(),
                    crate::state::ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        let bytes = b"PK a watch-together Yapp".to_vec();
        let hash = hub_core::webxdc::app_bundle_hash(&bytes);
        let sent = serde_json::to_value(
            state
                .scoped_send_app(
                    &space,
                    &channel,
                    "watch.xdc".to_owned(),
                    bytes,
                    Some(("Watch".to_owned(), None, hash)),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let create = sent["operationId"].as_str().unwrap().to_owned();
        let record = state
            .webxdc_channel_instance(&space, &channel, &create)
            .await
            .unwrap()
            .expect("the message starts a Yapp");
        let account = state.event_account_id().unwrap();

        let Ok(joined) = state.webxdc_realtime_join(account, record.instance).await else {
            panic!("a channel Yapp joins its live session");
        };
        assert_eq!(joined.carrier, RealtimeCarrier::Channel);
        assert!(state.app.scoped_rooms().app_live_joined(&record.instance));
        state
            .webxdc_channel_realtime_send(account, record.instance, b"beat 1".to_vec())
            .expect("a frame goes out");
        state.webxdc_realtime_leave(account, record.instance, RealtimeCarrier::Channel);
        assert!(!state.app.scoped_rooms().app_live_joined(&record.instance));
    }
}
