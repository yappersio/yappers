//! T18's local aggregate DTO. Unlock only to open retained encrypted unread text; never
//! creates/publishes anything or waits for the network mutex.
use hub_app::{ScopedDashboardChannel, ScopedDashboardParticipant, ScopedSpaceDashboard};
use hub_core::limits::MAX_JS_SAFE_INTEGER;
use serde::Serialize;

use super::scoped_channel_access::{ScopedChannelModeDto, scoped_channel_mode_dto};
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_projection_error, parse_scoped_room_id, scoped_channel_type,
    scoped_stale_binding,
};
use super::{
    DesktopState, DesktopStateError, ScopedChannelType, StartupAccount, encode_id, now_ms,
};
use crate::latency_trace::CommandTrace;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpacesDashboardResponse {
    account_id: String,
    spaces: Vec<SpaceDto>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceDto {
    space_id: String,
    member_count: u32,
    online_count: Option<u32>,
    unread_count: u32,
    mention_count: u32,
    mentions_partial: bool,
    last_activity_ms: Option<u64>,
    channels: Vec<ChannelDto>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChannelDto {
    channel_id: String,
    name: String,
    icon: Option<String>,
    is_private: bool,
    mode: ScopedChannelModeDto,
    channel_type: ScopedChannelType,
    unread_count: u32,
    mention_count: u32,
    mentions_partial: bool,
    last_activity_ms: Option<u64>,
    participants: Vec<ParticipantDto>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParticipantDto {
    account_id: String,
    display_name: Option<String>,
    blocked: bool,
    muted: bool,
    deafened: bool,
}
fn participant_dto(person: ScopedDashboardParticipant) -> ParticipantDto {
    ParticipantDto {
        account_id: encode_id(person.account_id.as_bytes()),
        display_name: person.display_name,
        blocked: person.blocked,
        muted: person.muted,
        deafened: person.deafened,
    }
}
fn channel_dto(row: ScopedDashboardChannel, now: u64) -> ChannelDto {
    let channel = row.summary;
    ChannelDto {
        channel_id: encode_id(channel.channel_id.as_bytes()),
        name: channel.name.as_str().to_owned(),
        icon: channel.icon.map(|icon| icon.as_str().to_owned()),
        is_private: channel.is_private,
        mode: scoped_channel_mode_dto(channel.mode),
        channel_type: scoped_channel_type(channel.channel_type),
        unread_count: channel.unread_count,
        mention_count: row.mention_count,
        mentions_partial: row.mentions_partial,
        last_activity_ms: row.last_activity_ms.map(|time| time.min(now)),
        participants: row.participants.into_iter().map(participant_dto).collect(),
    }
}
fn space_dto(row: ScopedSpaceDashboard, now: u64) -> SpaceDto {
    SpaceDto {
        space_id: encode_id(row.room_id.as_bytes()),
        member_count: row.member_count,
        online_count: row.online_count,
        unread_count: row.unread_count,
        mention_count: row.mention_count,
        mentions_partial: row.mentions_partial,
        last_activity_ms: row.last_activity_ms.map(|time| time.min(now)),
        channels: row
            .channels
            .into_iter()
            .map(|channel| channel_dto(channel, now))
            .collect(),
    }
}

impl DesktopState {
    pub async fn scoped_spaces_dashboard(
        &self,
    ) -> Result<ScopedSpacesDashboardResponse, DesktopStateError> {
        self.scoped_spaces_dashboard_for(None).await
    }

    pub async fn scoped_spaces_dashboard_for(
        &self,
        space_ids: Option<Vec<String>>,
    ) -> Result<ScopedSpacesDashboardResponse, DesktopStateError> {
        if space_ids.as_ref().is_some_and(|ids| ids.len() > 200) {
            return Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput));
        }
        let selected = space_ids
            .map(|ids| {
                ids.iter()
                    .map(|id| parse_scoped_room_id(id))
                    .collect::<Result<std::collections::BTreeSet<_>, _>>()
            })
            .transpose()?;
        let mut trace = CommandTrace::start("spaces_dashboard");
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        trace.locked();
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            device.lock();
            return Err(scoped_stale_binding());
        };
        // Every Space's store reads, permission settling and index builds hand the worker's
        // other tasks on, as every other store read does (code review P5 #5).
        let result = hub_app::run_store_work(|| match selected {
            Some(rooms) => self.app.scoped_rooms().spaces_dashboard_for(
                device.signing_device(),
                &rooms.into_iter().collect::<Vec<_>>(),
            ),
            None => self
                .app
                .scoped_rooms()
                .spaces_dashboard(device.signing_device()),
        });
        device.lock();
        let spaces = result.map_err(map_scoped_projection_error)?;
        // Keep signed author times within this display clock and JavaScript's exact integer range.
        let now = now_ms().min(MAX_JS_SAFE_INTEGER);
        Ok(ScopedSpacesDashboardResponse {
            account_id: encode_id(identity.account_id().as_bytes()),
            spaces: spaces
                .into_iter()
                .map(|space| space_dto(space, now))
                .collect(),
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dashboard_refuses_an_uninitialized_device() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(state.scoped_spaces_dashboard().await.is_err());
    }

    #[tokio::test]
    async fn dashboard_echoes_account_without_waiting_for_network_or_marking_messages_read() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let created = serde_json::to_value(
            state
                .scoped_create_space_with_default_channels(
                    "Dashboard".to_owned(),
                    "approval".to_owned(),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let space = created["spaceId"].as_str().unwrap().to_owned();
        let channels =
            serde_json::to_value(state.scoped_space_channels(space.clone()).await.unwrap())
                .unwrap();
        let channel = channels["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["channelType"] == "text")
            .unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        state
            .scoped_send_message(space, channel, "local unread".to_owned())
            .await
            .unwrap();
        let StartupAccount::Ready(identity) = state.ready_account().unwrap() else {
            panic!("ready");
        };
        let _held_network = state.network.lock().await;
        for _ in 0..2 {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                state.scoped_spaces_dashboard(),
            )
            .await
            .expect("local dashboard never acquires the network mutex")
            .unwrap();
            let json = serde_json::to_value(response).unwrap();
            assert_eq!(
                json["accountId"],
                encode_id(identity.account_id().as_bytes())
            );
            assert_eq!(json["spaces"][0]["memberCount"], 1);
            assert_eq!(json["spaces"][0]["unreadCount"], 0);
            assert_eq!(json["spaces"][0]["mentionCount"], 0);
            assert_eq!(json["spaces"][0]["mentionsPartial"], false);
            assert_eq!(json["spaces"][0]["channels"].as_array().unwrap().len(), 2);
        }
    }

    #[test]
    fn dashboard_dto_preserves_partial_null_counts_and_clamps_display_timestamps() {
        let row = ScopedSpaceDashboard {
            room_id: hub_core::ids::RoomId::from_bytes([1; 32]),
            member_count: 7,
            online_count: None,
            unread_count: 100,
            mention_count: 0,
            mentions_partial: true,
            last_activity_ms: Some(u64::MAX),
            channels: Vec::new(),
        };
        let dto = serde_json::to_value(space_dto(row, 1234)).unwrap();
        assert_eq!(dto["onlineCount"], serde_json::Value::Null);
        assert_eq!(dto["lastActivityMs"], 1234);
        assert_eq!(dto["mentionsPartial"], true);
    }
}
