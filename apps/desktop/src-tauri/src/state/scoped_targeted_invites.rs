//! "Invites you sent" (test round T69): the targeted invites this account
//! signed in a Space and their current lifecycle. Never unlocks, signs,
//! drains an index or starts networking, and claims nothing about delivery.
use super::scoped_moderation_log::CursorBinding;
use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};
use hub_app::ScopedTargetedInviteRow;
use hub_core::{ids::RoomOperationId, limits::MAX_JS_SAFE_INTEGER};
use serde::{Deserialize, Serialize};

const MAX_CURSOR_BYTES: usize = 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedTargetedInvitesResponse {
    account_id: String,
    local_device_id: String,
    local_device_generation: u32,
    space_id: String,
    /// The local time the lifecycle (expiry included) was judged at.
    captured_at_ms: u64,
    rows: Vec<Row>,
    partial: bool,
    next_cursor: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    invite_operation_id: String,
    target_account_id: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
    lifecycle: &'static str,
    accepted_operation_id: Option<String>,
}
fn row(value: ScopedTargetedInviteRow) -> Row {
    Row {
        invite_operation_id: encode_id(value.invite_operation_id.as_bytes()),
        target_account_id: encode_id(value.target_account_id.as_bytes()),
        issued_at_ms: value.issued_at_ms.min(MAX_JS_SAFE_INTEGER),
        expires_at_ms: value.expires_at_ms.min(MAX_JS_SAFE_INTEGER),
        lifecycle: value.lifecycle,
        accepted_operation_id: value
            .accepted_operation_id
            .map(|id| encode_id(id.as_bytes())),
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    binding: CursorBinding,
    after: String,
}
impl Cursor {
    fn decode(text: &str, binding: &CursorBinding) -> Result<RoomOperationId, DesktopStateError> {
        if text.len() > MAX_CURSOR_BYTES {
            return Err(scoped_invalid_input());
        }
        let value: Self = serde_json::from_str(text).map_err(|_| scoped_invalid_input())?;
        if value.binding != *binding {
            return Err(scoped_invalid_input());
        }
        parse_scoped_operation_id(&value.after)
    }
    fn encode(
        after: RoomOperationId,
        binding: &CursorBinding,
    ) -> Result<String, DesktopStateError> {
        serde_json::to_string(&Self {
            binding: binding.clone(),
            after: encode_id(after.as_bytes()),
        })
        .map_err(|_| scoped_invalid_input())
    }
}
impl DesktopState {
    pub async fn scoped_targeted_invites(
        &self,
        space_id: String,
        cursor: Option<String>,
    ) -> Result<ScopedTargetedInvitesResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let space_id = encode_id(room.as_bytes());
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let _operation = self.operations.write().await;
        self.readonly_device_binding(context)?;
        let binding = CursorBinding::new(&space_id, context);
        let after = cursor
            .as_deref()
            .map(|text| Cursor::decode(text, &binding))
            .transpose()?;
        let captured_at_ms = now_ms()?.min(MAX_JS_SAFE_INTEGER);
        let page = self
            .app
            .scoped_rooms()
            .targeted_invites(room, after, captured_at_ms)
            .map_err(map_scoped_room_error)?;
        self.readonly_device_binding(context)?;
        Ok(ScopedTargetedInvitesResponse {
            account_id: encode_id(context.identity.account_id().as_bytes()),
            local_device_id: encode_id(context.identity.device_id().as_bytes()),
            local_device_generation: context.identity.device_generation(),
            space_id,
            captured_at_ms,
            rows: page.rows.into_iter().map(row).collect(),
            partial: page.partial,
            next_cursor: page
                .next_cursor
                .map(|after| Cursor::encode(after, &binding))
                .transpose()?,
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::super::NetworkOperationContext;
    use super::*;

    fn binding(room: &str, context: NetworkOperationContext) -> CursorBinding {
        CursorBinding::new(room, context)
    }

    #[tokio::test]
    async fn targeted_invites_are_bound_readonly_and_never_wait_for_the_network() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let device = state.app.unlock_local_device_windows().unwrap();
        let rooms = state.app.scoped_rooms();
        let now = now_ms().unwrap();
        let space = rooms
            .create_space(device.signing_device(), "Sent", now)
            .unwrap();
        let target = hub_core::ids::AccountId::from_bytes([0x5a; 32]);
        let invite = rooms
            .invite(device.signing_device(), space.room_id, target, now + 1)
            .unwrap()
            .invite_operation
            .unsigned
            .operation_id;
        device.lock();
        let revision = state.revision.load(std::sync::atomic::Ordering::Acquire);
        let _network = state.network.lock().await;
        let space_id = encode_id(space.room_id.as_bytes());
        let response = state
            .scoped_targeted_invites(space_id.clone(), None)
            .await
            .unwrap();
        assert_eq!(response.local_device_generation, 1);
        assert!(!response.partial && response.next_cursor.is_none());
        assert_eq!(response.rows.len(), 1);
        assert_eq!(
            response.rows[0].invite_operation_id,
            encode_id(invite.as_bytes())
        );
        assert_eq!(response.rows[0].lifecycle, "available");
        assert_eq!(
            revision,
            state.revision.load(std::sync::atomic::Ordering::Acquire)
        );

        let context = state
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await
            .unwrap();
        let bound = binding(&space_id, context);
        let encoded = Cursor::encode(invite, &bound).unwrap();
        assert!(encoded.len() <= MAX_CURSOR_BYTES);
        assert_eq!(Cursor::decode(&encoded, &bound).unwrap(), invite);
        let other_room = binding(&"ee".repeat(32), context);
        assert!(Cursor::decode(&encoded, &other_room).is_err());
        let long = "x".repeat(MAX_CURSOR_BYTES + 1);
        assert!(Cursor::decode(&long, &bound).is_err());
        state.begin_network_generation();
        assert!(state.readonly_device_binding(context).is_err());
        let fresh = state
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await
            .unwrap();
        let renewed = binding(&space_id, fresh);
        assert!(Cursor::decode(&encoded, &renewed).is_err());
    }
}
