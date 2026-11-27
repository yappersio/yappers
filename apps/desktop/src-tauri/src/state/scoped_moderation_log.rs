//! Local moderation evidence; never unlocks, signs, drains an index or starts networking.
use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
};
use super::{DesktopState, DesktopStateError, NetworkOperationContext, encode_id, now_ms};
use hub_app::{ScopedModerationLogCursor, ScopedModerationLogRow};
use hub_core::{ids::RoomScopeId, limits::MAX_JS_SAFE_INTEGER};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedModerationLogResponse {
    account_id: String,
    local_device_id: String,
    local_device_generation: u32,
    space_id: String,
    captured_at_ms: u64,
    rows: Vec<Row>,
    partial: bool,
    next_cursor: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    operation_id: String,
    created_at_ms: u64,
    actor_account_id: String,
    actor_display_name: Option<String>,
    action: &'static str,
    status: &'static str,
    reason: Option<&'static str>,
    target_account_id: Option<String>,
    channel_id: Option<String>,
    target_operation_id: Option<String>,
    role_id: Option<String>,
    voidable: bool,
    /// ADR 0066 key custody: the "arrived after removal" note.
    arrived_after_removal: bool,
    /// Moderation pack: a timeout row's end.
    until_ms: Option<u64>,
    /// Moderation pack: a join guard row's link joins per window.
    join_max: Option<u32>,
    join_per_minutes: Option<u32>,
}
fn row(value: ScopedModerationLogRow) -> Row {
    Row {
        operation_id: encode_id(value.operation_id.as_bytes()),
        created_at_ms: value.created_at_ms.min(MAX_JS_SAFE_INTEGER),
        actor_account_id: encode_id(value.actor_account_id.as_bytes()),
        actor_display_name: value.actor_display_name,
        action: value.action,
        status: value.status,
        reason: value.reason,
        target_account_id: value.target_account_id.map(|id| encode_id(id.as_bytes())),
        channel_id: value.channel_id.map(|id| encode_id(id.as_bytes())),
        target_operation_id: value.target_operation_id.map(|id| encode_id(id.as_bytes())),
        role_id: value.role_id.map(|id| encode_id(id.as_bytes())),
        voidable: value.voidable,
        arrived_after_removal: value.arrived_after_removal,
        until_ms: value.until_ms.map(|until| until.min(MAX_JS_SAFE_INTEGER)),
        join_max: value.join_rate.map(|(max, _)| max),
        join_per_minutes: value.join_rate.map(|(_, minutes)| minutes),
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CursorBinding {
    room: String,
    account: String,
    device: String,
    generation: u32,
    session: u64,
    network: u64,
}
impl CursorBinding {
    pub(super) fn new(room: &str, context: NetworkOperationContext) -> Self {
        Self {
            room: room.into(),
            account: encode_id(context.identity.account_id().as_bytes()),
            device: encode_id(context.identity.device_id().as_bytes()),
            generation: context.identity.device_generation(),
            session: context.session_id,
            network: context.network_generation,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    binding: CursorBinding,
    done: bool,
    governance: Option<String>,
    scope: Option<String>,
    active: Option<String>,
    position: Option<Vec<u8>>,
}
impl Cursor {
    fn decode(
        text: &str,
        binding: &CursorBinding,
    ) -> Result<ScopedModerationLogCursor, DesktopStateError> {
        if text.len() > 2048 {
            return Err(scoped_invalid_input());
        }
        let value: Self = serde_json::from_str(text).map_err(|_| scoped_invalid_input())?;
        if value.binding != *binding || value.position.as_ref().is_some_and(|pos| pos.len() != 108)
        {
            return Err(scoped_invalid_input());
        }
        let scope = |text: String| {
            parse_scoped_operation_id(&text).map(|id| RoomScopeId::from_bytes(*id.as_bytes()))
        };
        Ok(ScopedModerationLogCursor {
            governance_done: value.done,
            governance_after: value
                .governance
                .as_deref()
                .map(parse_scoped_operation_id)
                .transpose()?,
            scope_after: value.scope.map(scope).transpose()?,
            active_scope: value.active.map(scope).transpose()?,
            position_after: value.position,
        })
    }
    fn encode(
        value: ScopedModerationLogCursor,
        binding: &CursorBinding,
    ) -> Result<String, DesktopStateError> {
        serde_json::to_string(&Self {
            binding: binding.clone(),
            done: value.governance_done,
            governance: value.governance_after.map(|id| encode_id(id.as_bytes())),
            scope: value.scope_after.map(|id| encode_id(id.as_bytes())),
            active: value.active_scope.map(|id| encode_id(id.as_bytes())),
            position: value.position_after,
        })
        .map_err(|_| scoped_invalid_input())
    }
}
impl DesktopState {
    pub async fn scoped_moderation_log(
        &self,
        space_id: String,
        cursor: Option<String>,
    ) -> Result<ScopedModerationLogResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let space_id = encode_id(room.as_bytes());
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let _operation = self.operations.write().await;
        self.readonly_device_binding(context)?;
        let binding = CursorBinding::new(&space_id, context);
        let cursor = cursor
            .as_deref()
            .map(|text| Cursor::decode(text, &binding))
            .transpose()?;
        let page = self
            .app
            .scoped_rooms()
            .moderation_log(room, cursor)
            .map_err(map_scoped_room_error)?;
        self.readonly_device_binding(context)?;
        Ok(ScopedModerationLogResponse {
            account_id: encode_id(context.identity.account_id().as_bytes()),
            local_device_id: encode_id(context.identity.device_id().as_bytes()),
            local_device_generation: context.identity.device_generation(),
            space_id: space_id.clone(),
            captured_at_ms: now_ms()?.min(MAX_JS_SAFE_INTEGER),
            rows: page.rows.into_iter().map(row).collect(),
            partial: page.partial,
            next_cursor: page
                .next_cursor
                .map(|cursor| Cursor::encode(cursor, &binding))
                .transpose()?,
        })
    }
    /// The exact active local device of the captured session, read without
    /// activating the account (also the guard of `scoped_targeted_invites`).
    pub(super) fn readonly_device_binding(
        &self,
        context: NetworkOperationContext,
    ) -> Result<(), DesktopStateError> {
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let devices = self
            .app
            .devices()
            .list_readonly()
            .map_err(|_| DesktopStateError::DeviceProjection)?;
        if devices.account_id != context.identity.account_id()
            || !devices.devices.iter().any(|device| {
                device.is_local
                    && device.status == hub_app::DeviceAuthorityStatus::Active
                    && device.device_id == context.identity.device_id()
                    && device.device_generation == context.identity.device_generation()
                    && device.iroh_endpoint_id == Some(context.identity.iroh_endpoint_id())
            })
        {
            return Err(DesktopStateError::DeviceProjection);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_is_room_bound_bounded_and_round_trips_a_position() {
        let binding = CursorBinding {
            room: "ab".repeat(32),
            account: "bc".repeat(32),
            device: "cd".repeat(32),
            generation: 1,
            session: 7,
            network: 9,
        };
        let cursor = ScopedModerationLogCursor {
            governance_done: true,
            governance_after: None,
            scope_after: None,
            active_scope: Some(RoomScopeId::from_bytes([3; 32])),
            position_after: Some(vec![3; 108]),
        };
        let encoded = Cursor::encode(cursor.clone(), &binding).unwrap();
        assert!(encoded.len() <= 2048);
        assert_eq!(Cursor::decode(&encoded, &binding).unwrap(), cursor);
        for changed in [
            CursorBinding {
                room: "ee".repeat(32),
                ..binding.clone()
            },
            CursorBinding {
                account: "ee".repeat(32),
                ..binding.clone()
            },
            CursorBinding {
                device: "ee".repeat(32),
                ..binding.clone()
            },
            CursorBinding {
                generation: 2,
                ..binding.clone()
            },
            CursorBinding {
                session: 8,
                ..binding.clone()
            },
            CursorBinding {
                network: 10,
                ..binding.clone()
            },
        ] {
            assert!(Cursor::decode(&encoded, &changed).is_err());
        }
        assert!(Cursor::decode(&"x".repeat(2049), &binding).is_err());
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn fresh_bound_query_never_waits_for_network_or_mutates_revision() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let device = state.app.unlock_local_device_windows().unwrap();
        let space = state
            .app
            .scoped_rooms()
            .create_space(device.signing_device(), "Audit", now_ms().unwrap())
            .unwrap();
        device.lock();
        let revision = state.revision.load(std::sync::atomic::Ordering::Acquire);
        let _network = state.network.lock().await;
        let response = state
            .scoped_moderation_log(encode_id(space.room_id.as_bytes()), None)
            .await
            .unwrap();
        assert_eq!(response.local_device_generation, 1);
        assert_eq!(
            revision,
            state.revision.load(std::sync::atomic::Ordering::Acquire)
        );
        let context = state
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await
            .unwrap();
        state.begin_network_generation();
        assert!(state.readonly_device_binding(context).is_err());
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn binding_read_never_activates_or_rebuilds_the_account_view() {
        use hub_viewbase::{ManifestCatalog, validate_complete_governance};
        const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let directory = tempfile::tempdir().unwrap();
        let sibling_directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let sibling = DesktopState::open(Some(sibling_directory.path())).unwrap();
        state
            .create_seeded_account_fixture(SEED.into())
            .await
            .unwrap();
        sibling
            .create_seeded_account_fixture(SEED.into())
            .await
            .unwrap();
        let context = state
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await
            .unwrap();
        let account = context.identity.account_id();
        let load = |from: &DesktopState| {
            from.app
                .store()
                .governance()
                .load_page(account, None, 512)
                .unwrap()
                .operations
        };
        let mut operations = load(&state);
        for op in load(&sibling) {
            if !operations
                .iter()
                .any(|old| old.unsigned.governance_op_id == op.unsigned.governance_op_id)
            {
                operations.push(op);
            }
        }
        let complete = validate_complete_governance(account, &operations).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        state
            .app
            .store()
            .merge_governance_with_manifest(
                &operations,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
        // The sibling's enrollment leaves the materialized view stale; an account activation
        // would rebuild it and make the checkpoint current again.
        let checkpoint = || {
            state
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(account)
                .unwrap()
        };
        assert!(checkpoint().is_none());
        let revision = state.revision();
        state.readonly_device_binding(context).unwrap();
        assert!(
            checkpoint().is_none(),
            "the binding read must not activate the account or rebuild its view"
        );
        assert_eq!(state.revision(), revision);
    }
}
