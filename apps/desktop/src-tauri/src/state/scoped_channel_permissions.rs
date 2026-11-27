//! Scoped-room desktop commands' state methods for a channel's permission
//! overrides (7f, P-ROLE-PERMISSIONS-2): what the local account may do in one
//! channel -- its own effective permissions there, the Space's Everyone mask
//! and the channel's overrides -- and the write of one override. Beside
//! `scoped_channel_access.rs` rather than folded into it: access decides who
//! reads a channel, these decide what its readers may do (add reactions,
//! attach files, pin messages, stream).
//!
//! Reuses `scoped_spaces.rs`'s id parsers and `ScopedRoomError` mapping, and
//! `scoped_roles.rs`'s permission names and write order, and adds no mapping
//! of its own. The read needs a Space member that reads the channel (anyone
//! else is `scoped_not_member` or `scoped_no_channel_access`); the write
//! needs `manage_roles` and every permission it names in the local account's
//! own effective permissions of the channel, and a role target that stands
//! (`scoped_not_found` otherwise), as `set_channel_permission_override`
//! decides; every refusal of the Space's rules is `scoped_rejected`.
//!
//! # Targets and permissions on the bridge
//!
//! An override's target crosses as `{kind: "everyone"}` or
//! `{kind: "role", roleId}`; a target of a kind this build does not know is
//! never listed. Its `allow` and `deny` cross as permission names in
//! ascending order (`scoped_roles.rs`), never as a mask, and may name only the
//! permissions a channel overrides (`RoomPermissions::CHANNEL_OVERRIDABLE`)
//! and none in both -- anything else is `scoped_invalid_input` before the
//! device is unlocked or anything is signed. An override states a target's
//! whole layer: both lists empty is the same as no override, and an override
//! set that way stays listed with both lists empty. The owner and the Admins
//! hold every permission in every channel whatever the overrides say.
//!
//! # Categories (ADR 0061)
//!
//! A category has overrides of its own, written once per change and read by
//! every channel synced with it. The channel read says whether the channel
//! is `synced` and names its live `categoryId`; its `overrides` are the ones
//! that apply, the category's while synced. `scoped_category_permissions`
//! reads a category's overrides (with the local account's Space-wide
//! permissions), `scoped_set_category_permission_override` writes one, and
//! `scoped_sync_channel_permissions` makes a channel follow its category
//! again. Editing a synced channel's override makes it keep its own.

use hub_app::{
    ScopedCategoryPermissions, ScopedChannelPermissionOverride, ScopedChannelPermissions,
};
use hub_core::{
    room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
};
use serde::{Deserialize, Serialize};

use super::scoped_roles::{parse_scoped_permissions, scoped_permission_names};
use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_space_settings::parse_scoped_category_id;
use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_channel_id, parse_scoped_operation_id,
    parse_scoped_room_id, scoped_invalid_input,
};
use super::{DesktopState, DesktopStateError, encode_id};

// -- Input types --

/// The target of a channel permission override as the frontend names one
/// (see this module's own doc); its role id is parsed before anything is
/// unlocked or signed.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ScopedPermissionTargetInput {
    Everyone,
    Role { role_id: String },
}

fn parse_scoped_permission_target(
    target: &ScopedPermissionTargetInput,
) -> Result<RoomPermissionOverrideTarget, DesktopStateError> {
    Ok(match target {
        ScopedPermissionTargetInput::Everyone => RoomPermissionOverrideTarget::Everyone,
        ScopedPermissionTargetInput::Role { role_id } => {
            let role_id = parse_scoped_operation_id(role_id)?;
            // No role is defined under the zero id; the wire refuses it.
            if role_id.as_bytes() == &[0; 32] {
                return Err(scoped_invalid_input());
            }
            RoomPermissionOverrideTarget::Role { role_id }
        }
    })
}

/// The mask `names` states (`scoped_roles.rs`'s own parsing), when it names
/// only permissions a channel overrides.
fn parse_scoped_overridable_permissions(
    names: &[String],
) -> Result<RoomPermissions, DesktopStateError> {
    let permissions = parse_scoped_permissions(names)?;
    if RoomPermissions::CHANNEL_OVERRIDABLE.contains(permissions) {
        Ok(permissions)
    } else {
        Err(scoped_invalid_input())
    }
}

// -- Response DTOs --

/// Mirrors `current_channel_permissions`: `permissions` is what the local
/// account may do in the channel, `everyone` the Space's Everyone mask, and
/// `overrides` the channel's overrides, each with its target.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedChannelPermissionsResponse {
    permissions: Vec<&'static str>,
    everyone: Vec<&'static str>,
    overrides: Vec<ScopedChannelPermissionOverrideDto>,
    /// ADR 0061: whether the channel follows its category's overrides.
    synced: bool,
    /// The live category the channel sits in.
    category_id: Option<String>,
    /// ADR 0061: the category whose overrides apply, wherever the channel
    /// sits (another one, or a deleted one, until it is synced again).
    source: Option<ScopedPermissionSourceDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedPermissionSourceDto {
    category_id: String,
    name: String,
    archived: bool,
}

/// ADR 0061: a category's overrides, with the local account's Space-wide
/// permissions.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCategoryPermissionsResponse {
    permissions: Vec<&'static str>,
    everyone: Vec<&'static str>,
    overrides: Vec<ScopedChannelPermissionOverrideDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedChannelPermissionOverrideDto {
    target: ScopedPermissionTargetDto,
    allow: Vec<&'static str>,
    deny: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum ScopedPermissionTargetDto {
    Everyone,
    Role { role_id: String },
}

fn scoped_channel_permissions_response(
    held: ScopedChannelPermissions,
) -> ScopedChannelPermissionsResponse {
    ScopedChannelPermissionsResponse {
        permissions: scoped_permission_names(held.permissions),
        everyone: scoped_permission_names(held.everyone),
        overrides: override_dtos(held.overrides),
        synced: held.synced,
        category_id: held
            .category_id
            .map(|category_id| encode_id(category_id.as_bytes())),
        source: held.source.map(|source| ScopedPermissionSourceDto {
            category_id: encode_id(source.category_id.as_bytes()),
            name: source.name,
            archived: source.archived,
        }),
    }
}

fn scoped_category_permissions_response(
    held: ScopedCategoryPermissions,
) -> ScopedCategoryPermissionsResponse {
    ScopedCategoryPermissionsResponse {
        permissions: scoped_permission_names(held.permissions),
        everyone: scoped_permission_names(held.everyone),
        overrides: override_dtos(held.overrides),
    }
}

fn override_dtos(
    overrides: Vec<ScopedChannelPermissionOverride>,
) -> Vec<ScopedChannelPermissionOverrideDto> {
    overrides
        .into_iter()
        .filter_map(|layer| {
            let target = match layer.target {
                RoomPermissionOverrideTarget::Everyone => ScopedPermissionTargetDto::Everyone,
                RoomPermissionOverrideTarget::Role { role_id } => ScopedPermissionTargetDto::Role {
                    role_id: encode_id(role_id.as_bytes()),
                },
                // A future target is never active, so never listed.
                RoomPermissionOverrideTarget::Unknown { .. } => return None,
            };
            Some(ScopedChannelPermissionOverrideDto {
                target,
                allow: scoped_permission_names(layer.allow),
                deny: scoped_permission_names(layer.deny),
            })
        })
        .collect()
}

impl DesktopState {
    /// Signs nothing, so this never unlocks the device (7f). Needs a Space
    /// member that reads the channel.
    pub async fn scoped_channel_permissions(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedChannelPermissionsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .current_channel_permissions(room_id, channel_id)
            .map(scoped_channel_permissions_response)
            .map_err(map_scoped_room_error)
    }

    /// Replaces the target's whole override of the channel with `allow` and
    /// `deny` (7f); both empty clears it. Needs `manage_roles`, access to the
    /// channel and every permission named among the local account's own in
    /// it.
    pub async fn scoped_set_channel_permission_override(
        &self,
        space_id: String,
        channel_id: String,
        target: ScopedPermissionTargetInput,
        allow: Vec<String>,
        deny: Vec<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let target = parse_scoped_permission_target(&target)?;
        let allow = parse_scoped_overridable_permissions(&allow)?;
        let deny = parse_scoped_overridable_permissions(&deny)?;
        if allow.intersection(deny) != RoomPermissions::NONE {
            return Err(scoped_invalid_input());
        }
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.set_channel_permission_override(
                device, room_id, channel_id, target, allow, deny, now,
            )
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// ADR 0061: a category's overrides. Signs nothing. Needs a Space member.
    pub async fn scoped_category_permissions(
        &self,
        space_id: String,
        category_id: String,
    ) -> Result<ScopedCategoryPermissionsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let category_id = parse_scoped_category_id(&category_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .current_category_permissions(room_id, category_id)
            .map(scoped_category_permissions_response)
            .map_err(map_scoped_room_error)
    }

    /// ADR 0061: replaces one target's override of a category; both lists
    /// empty clears it. Needs `manage_roles` and every permission named.
    pub async fn scoped_set_category_permission_override(
        &self,
        space_id: String,
        category_id: String,
        target: ScopedPermissionTargetInput,
        allow: Vec<String>,
        deny: Vec<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let category_id = parse_scoped_category_id(&category_id)?;
        let target = parse_scoped_permission_target(&target)?;
        let allow = parse_scoped_overridable_permissions(&allow)?;
        let deny = parse_scoped_overridable_permissions(&deny)?;
        if allow.intersection(deny) != RoomPermissions::NONE {
            return Err(scoped_invalid_input());
        }
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.set_category_permission_override(
                device,
                room_id,
                category_id,
                target,
                allow,
                deny,
                now,
            )
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// ADR 0061: "sync with category". Needs `manage_roles` and a channel
    /// in a live category.
    pub async fn scoped_sync_channel_permissions(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.sync_channel_permissions(device, room_id, channel_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// ADR 0061: a channel following a category keeps what applies now as
    /// its own. Needs `manage_roles`.
    pub async fn scoped_keep_own_channel_permissions(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.keep_own_channel_permissions(device, room_id, channel_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::state::{ScopedChannelAccessChoice, ScopedErrorKind};

    /// `scoped_channel_access.rs`'s own `ready_state` test-harness
    /// convention: a fresh account, no network. The returned directory owns
    /// the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    /// A Space and an open channel of it, both owned by `state`'s account.
    async fn owned_channel(state: &DesktopState) -> (String, String) {
        let created = state
            .scoped_create_space("Permission Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let created = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let channel_id = serde_json::to_value(created).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        (space_id, channel_id)
    }

    async fn permissions_of(state: &DesktopState, space_id: &str, channel_id: &str) -> Value {
        let held = state
            .scoped_channel_permissions(space_id.to_owned(), channel_id.to_owned())
            .await
            .unwrap();
        serde_json::to_value(held).unwrap()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// `result` is the refusal `kind` names.
    #[track_caller]
    fn assert_refused<T: std::fmt::Debug>(
        result: Result<T, DesktopStateError>,
        kind: ScopedErrorKind,
    ) {
        match result {
            Err(DesktopStateError::Scoped(refused)) => assert_eq!(refused, kind),
            other => panic!("expected {kind:?}, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_override_is_listed_with_its_target_and_the_owner_keeps_everything() {
        let (_directory, owner) = ready_state().await;
        let (space_id, channel_id) = owned_channel(&owner).await;

        let before = permissions_of(&owner, &space_id, &channel_id).await;
        // The owner holds every permission, by its stable name, in ascending
        // name order: the thread permissions among them.
        let all = scoped_permission_names(RoomPermissions::ALL_ASSIGNABLE);
        assert_eq!(all.len(), 27);
        let mut sorted = all.clone();
        sorted.sort_unstable();
        assert_eq!(all, sorted);
        for name in ["create_threads", "manage_threads", "send_in_threads"] {
            assert!(all.contains(&name), "{name}");
        }
        assert_eq!(before["permissions"], json!(all));
        assert_eq!(before["overrides"], json!([]));

        let set = owner
            .scoped_set_channel_permission_override(
                space_id.clone(),
                channel_id.clone(),
                ScopedPermissionTargetInput::Everyone,
                names(&["attach_files"]),
                names(&["pin_messages", "stream"]),
            )
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(set).unwrap()["operationId"]
                .as_str()
                .unwrap()
                .len(),
            64
        );

        let after = permissions_of(&owner, &space_id, &channel_id).await;
        assert_eq!(
            after["overrides"],
            json!([{
                "target": { "kind": "everyone" },
                "allow": ["attach_files"],
                "deny": ["pin_messages", "stream"],
            }])
        );
        // The owner holds every permission whatever an override says.
        assert_eq!(after["permissions"], before["permissions"]);

        // Both lists empty clears the layer; it stays listed, empty.
        owner
            .scoped_set_channel_permission_override(
                space_id.clone(),
                channel_id.clone(),
                ScopedPermissionTargetInput::Everyone,
                Vec::new(),
                Vec::new(),
            )
            .await
            .unwrap();
        let cleared = permissions_of(&owner, &space_id, &channel_id).await;
        assert_eq!(
            cleared["overrides"],
            json!([{ "target": { "kind": "everyone" }, "allow": [], "deny": [] }])
        );
    }

    #[tokio::test]
    async fn bad_override_input_is_rejected_as_invalid_input() {
        let (_directory, owner) = ready_state().await;
        let (space_id, channel_id) = owned_channel(&owner).await;
        let set = |target: ScopedPermissionTargetInput, allow: Vec<String>, deny: Vec<String>| {
            owner.scoped_set_channel_permission_override(
                space_id.clone(),
                channel_id.clone(),
                target,
                allow,
                deny,
            )
        };

        // A permission a channel does not override, an unknown name, a list
        // out of order, and a permission both allowed and denied.
        for (allow, deny) in [
            (names(&["ban"]), Vec::new()),
            (Vec::new(), names(&["not_a_permission"])),
            (names(&["stream", "attach_files"]), Vec::new()),
            (names(&["stream"]), names(&["stream"])),
        ] {
            assert_refused(
                set(ScopedPermissionTargetInput::Everyone, allow, deny).await,
                ScopedErrorKind::InvalidInput,
            );
        }
        for role_id in ["short".to_owned(), "00".repeat(32)] {
            assert_refused(
                set(
                    ScopedPermissionTargetInput::Role { role_id },
                    Vec::new(),
                    Vec::new(),
                )
                .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        assert_refused(
            owner
                .scoped_channel_permissions("short".to_owned(), channel_id.clone())
                .await,
            ScopedErrorKind::InvalidInput,
        );

        // Nothing was set.
        let held = permissions_of(&owner, &space_id, &channel_id).await;
        assert_eq!(held["overrides"], json!([]));
    }
}
