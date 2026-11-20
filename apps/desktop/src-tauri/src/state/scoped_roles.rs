//! Scoped-room desktop commands' state methods for Space roles and the
//! system Admin class (ADR 0055 plan slice S36b, owner decision 30), and the
//! Space's ownership transfer (plan slice S38): beside `scoped_moderation.rs`
//! rather than folded into it. Reuses
//! `scoped_spaces.rs`'s id parsers and its `ScopedRoomError`/
//! `ScopedProjectionError` mapping, and adds no mapping of its own:
//! `scoped_room_error_kind` already buckets every refusal these use cases
//! raise. A role, assignment or Admin standing that is not there to act on
//! (`RoleNotFound`, `RoleNotAssigned`, `NotAdmin`) is `scoped_not_found`; one
//! already in force (`RoleAlreadyAssigned`, `AlreadyAdmin`) and every refusal
//! the Space's rules decide -- no `manage_roles`, a bit its author does not
//! hold, raising one's own permission, the owner or an Admin as subject, an
//! Admin appointed or removed, or the Space transferred, by anyone but the
//! owner, a transfer to the owner itself -- are `scoped_rejected`; a
//! subject, new owner or local account that is no member is
//! `scoped_not_member`; and a name over a channel name's bound, a colour past
//! `0xFFFFFF` or a badge that is no kebab-case ASCII icon id within its bound
//! is `scoped_invalid_input`.
//!
//! # A role's look
//!
//! A role's colour crosses the bridge as its `0xRRGGBB` number, its badge as
//! the icon id, each `null` for the default, beside `hoist` (test round 1,
//! T10). A definition and an update each state all three in full, so an
//! update's `null` clears. The role list comes in the Space's role order,
//! first defined highest, and a member row lists its roles in the same
//! order, so its first role is its top role (`scoped_spaces.rs`).
//!
//! # Permissions on the bridge
//!
//! A permission mask crosses the bridge as the stable snake_case names of
//! its bits ([`SCOPED_PERMISSION_NAMES`]) in ascending name order, never as
//! the raw mask. A list the frontend sends must name only known permissions
//! in strictly ascending order -- so none twice -- or it is refused as
//! `scoped_invalid_input` before anything is unlocked or signed. The Space
//! summary (`scoped_spaces.rs`) states the local account's own permissions
//! the same way.
//!
//! Every write keeps `scoped_moderation.rs`'s own order -- ids and
//! permissions parsed first, the device unlocked with no lock held, the
//! binding checked under `self.operations` -- and reads the clock only after
//! that, under the lock its commit runs under.

use hub_app::{ScopedOwnershipOfferSummary, ScopedRoleLook, ScopedRoleSummary, ScopedRoomError};
use hub_core::{
    ids::RoomOperationId,
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomIconId, RoomRoleColor},
};
use hub_crypto::DeviceKeyBundle;
use serde::Serialize;

use crate::latency_trace::CommandTrace;

use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_account_id,
    parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// Every assignable permission ([`RoomPermissions`]) by its stable name, in
/// ascending name order: the order every permission list crosses the bridge
/// in, both ways (see this module's own doc).
const SCOPED_PERMISSION_NAMES: [(&str, RoomPermissions); 23] = [
    ("add_reactions", RoomPermissions::ADD_REACTIONS),
    ("attach_files", RoomPermissions::ATTACH_FILES),
    ("ban", RoomPermissions::BAN),
    (
        "delete_others_messages",
        RoomPermissions::DELETE_OTHERS_MESSAGES,
    ),
    ("edit_info", RoomPermissions::EDIT_INFO),
    ("install_app", RoomPermissions::INSTALL_APP),
    ("invite", RoomPermissions::INVITE),
    ("join_voice", RoomPermissions::JOIN_VOICE),
    ("kick", RoomPermissions::KICK),
    ("manage_channels", RoomPermissions::MANAGE_CHANNELS),
    ("manage_expressions", RoomPermissions::MANAGE_EXPRESSIONS),
    ("manage_roles", RoomPermissions::MANAGE_ROLES),
    ("manage_sounds", RoomPermissions::MANAGE_SOUNDS),
    ("manage_space", RoomPermissions::MANAGE_SPACE),
    ("mirror_space", RoomPermissions::MIRROR_SPACE),
    ("moderate_messages", RoomPermissions::MODERATE_MESSAGES),
    ("pin_messages", RoomPermissions::PIN_MESSAGES),
    ("send_message", RoomPermissions::SEND_MESSAGE),
    ("speak", RoomPermissions::SPEAK),
    ("stream", RoomPermissions::STREAM),
    ("unban", RoomPermissions::UNBAN),
    ("use_soundboard", RoomPermissions::USE_SOUNDBOARD),
    ("view_channel", RoomPermissions::VIEW_CHANNEL),
];

/// `permissions`' bits by name, in ascending name order.
pub(super) fn scoped_permission_names(permissions: RoomPermissions) -> Vec<&'static str> {
    SCOPED_PERMISSION_NAMES
        .iter()
        .filter(|(_, permission)| permissions.contains(*permission))
        .map(|(name, _)| *name)
        .collect()
}

/// The mask `names` states, when it names only known permissions in strictly
/// ascending order; `scoped_invalid_input` otherwise.
pub(super) fn parse_scoped_permissions(
    names: &[String],
) -> Result<RoomPermissions, DesktopStateError> {
    let mut permissions = RoomPermissions::NONE;
    let mut previous: Option<&str> = None;
    for name in names {
        let name = name.as_str();
        if previous.is_some_and(|previous| previous >= name) {
            return Err(scoped_invalid_input());
        }
        let (_, permission) = SCOPED_PERMISSION_NAMES
            .iter()
            .find(|(known, _)| *known == name)
            .ok_or_else(scoped_invalid_input)?;
        permissions = permissions.union(*permission);
        previous = Some(name);
    }
    Ok(permissions)
}

/// The look the bridge states, validated the way the wire validates it:
/// `scoped_invalid_input` for a colour past `0xFFFFFF` or a badge that is no
/// kebab-case ASCII icon id within its bound.
fn parse_scoped_role_look(
    color: Option<u32>,
    badge: Option<String>,
    hoist: bool,
) -> Result<ScopedRoleLook, DesktopStateError> {
    let color = color
        .map(RoomRoleColor::new)
        .transpose()
        .map_err(|_| scoped_invalid_input())?;
    let badge = badge
        .map(RoomIconId::new)
        .transpose()
        .map_err(|_| scoped_invalid_input())?;
    Ok(ScopedRoleLook {
        color,
        badge,
        hoist,
    })
}

// -- Response DTOs --

/// Mirrors `space_roles`' [`ScopedRoleSummary`] list: every role standing
/// here, in the Space's role order -- the order the roles were defined in,
/// the first highest -- each with its look and how many current members
/// hold it, beside every open ownership offer (ADR 0063).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceRolesResponse {
    roles: Vec<ScopedRoleSummaryDto>,
    offers: Vec<ScopedOwnershipOfferDto>,
}

/// `role_id` is the definition's own operation id, which every later
/// operation on the role names.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedDefineRoleResponse {
    role_id: String,
}

/// An unassignment's or an Admin removal's own operation ids, one per
/// assignment or appointment of the subject it ended, or an unpin's, one per
/// live pin of the message (ADR 0055 plan slice S42d), in the order they
/// were authored: never empty.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOperationsResponse {
    operation_ids: Vec<String>,
}

/// One open ownership offer (ADR 0063): its operation id, the heir, and
/// whether the local account is that heir (`mine`) or the offering owner
/// (`byMe`). The governance record carries no signing time to state.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedOwnershipOfferDto {
    offer_id: String,
    heir_account_id: String,
    mine: bool,
    by_me: bool,
}

fn scoped_ownership_offer_dto(offer: ScopedOwnershipOfferSummary) -> ScopedOwnershipOfferDto {
    ScopedOwnershipOfferDto {
        offer_id: encode_id(offer.offer_id.as_bytes()),
        heir_account_id: encode_id(offer.heir_account_id.as_bytes()),
        mine: offer.mine,
        by_me: offer.by_me,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedRoleSummaryDto {
    role_id: String,
    name: String,
    permissions: Vec<&'static str>,
    /// `0xRRGGBB`; `None` for the default colour.
    color: Option<u32>,
    /// An icon id of the app's built-in set; `None` for no badge.
    badge: Option<String>,
    hoist: bool,
    member_count: u32,
}

fn scoped_role_summary_dto(summary: ScopedRoleSummary) -> ScopedRoleSummaryDto {
    ScopedRoleSummaryDto {
        role_id: encode_id(summary.role_id.as_bytes()),
        name: summary.name.as_str().to_owned(),
        permissions: scoped_permission_names(summary.permissions),
        color: summary.color.map(RoomRoleColor::rgb),
        badge: summary.badge.map(|badge| badge.as_str().to_owned()),
        hoist: summary.hoist,
        member_count: u32::try_from(summary.member_count).unwrap_or(u32::MAX),
    }
}

pub(super) fn scoped_operations_response(
    operation_ids: Vec<RoomOperationId>,
) -> ScopedOperationsResponse {
    ScopedOperationsResponse {
        operation_ids: operation_ids
            .iter()
            .map(|operation_id| encode_id(operation_id.as_bytes()))
            .collect(),
    }
}

impl DesktopState {
    /// Signs nothing, so this never unlocks the device (ADR 0055 plan slice
    /// S36b).
    pub async fn scoped_space_roles(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceRolesResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("space_roles");
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        trace.locked();
        self.ready_account()?;
        let rooms = self.app.scoped_rooms();
        let roles = rooms
            .space_roles(room_id)
            .map_err(map_scoped_projection_error)?;
        let offers = rooms
            .space_ownership_offers(room_id)
            .map_err(map_scoped_projection_error)?;
        Ok(ScopedSpaceRolesResponse {
            roles: roles.into_iter().map(scoped_role_summary_dto).collect(),
            offers: offers.into_iter().map(scoped_ownership_offer_dto).collect(),
        })
    }

    /// Needs `manage_roles` and every bit of `permissions` (ADR 0055 plan
    /// slice S36b); `color`, `badge` and `hoist` are the role's look (see
    /// this module's own doc).
    pub async fn scoped_define_role(
        &self,
        space_id: String,
        name: String,
        permissions: Vec<String>,
        color: Option<u32>,
        badge: Option<String>,
        hoist: bool,
    ) -> Result<ScopedDefineRoleResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let permissions = parse_scoped_permissions(&permissions)?;
        let look = parse_scoped_role_look(color, badge, hoist)?;
        let scoped = self.app.scoped_rooms();
        let role_id = self
            .scoped_role_write(|device, now| {
                scoped.define_role(device, room_id, &name, permissions, look, now)
            })
            .await?;
        Ok(ScopedDefineRoleResponse {
            role_id: encode_id(role_id.as_bytes()),
        })
    }

    /// Replaces the role's name, permissions and look in full; needs
    /// `manage_roles` and every bit of `permissions`, and adds no bit to a
    /// role the local account holds itself (ADR 0055 plan slice S36b).
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_update_role(
        &self,
        space_id: String,
        role_id: String,
        name: String,
        permissions: Vec<String>,
        color: Option<u32>,
        badge: Option<String>,
        hoist: bool,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let role_id = parse_scoped_operation_id(&role_id)?;
        let permissions = parse_scoped_permissions(&permissions)?;
        let look = parse_scoped_role_look(color, badge, hoist)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.update_role(device, room_id, role_id, &name, permissions, look, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// Needs `manage_roles`; ends every assignment of the role (ADR 0055
    /// plan slice S36b).
    pub async fn scoped_delete_role(
        &self,
        space_id: String,
        role_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let role_id = parse_scoped_operation_id(&role_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| scoped.delete_role(device, room_id, role_id, now))
            .await
            .map(ScopedOperationResponse::new)
    }

    /// Needs `manage_roles` and every bit of the role; the subject is a
    /// current member that is neither the local account, the owner nor an
    /// Admin (ADR 0055 plan slice S36b).
    pub async fn scoped_assign_role(
        &self,
        space_id: String,
        role_id: String,
        account_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let role_id = parse_scoped_operation_id(&role_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.assign_role(device, room_id, role_id, account_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// Needs `manage_roles`, and only the owner takes a role from an Admin;
    /// answers one removal per assignment of the role in force (ADR 0055
    /// plan slice S36b).
    pub async fn scoped_unassign_role(
        &self,
        space_id: String,
        role_id: String,
        account_id: String,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let role_id = parse_scoped_operation_id(&role_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.unassign_role(device, room_id, role_id, account_id, now)
        })
        .await
        .map(scoped_operations_response)
    }

    /// Owner-only; the owner is never appointed (ADR 0055 plan slice S36b).
    pub async fn scoped_appoint_admin(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| scoped.appoint_admin(device, room_id, account_id, now))
            .await
            .map(ScopedOperationResponse::new)
    }

    /// Owner-only; answers one removal per appointment in force (ADR 0055
    /// plan slice S36b).
    pub async fn scoped_remove_admin(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| scoped.remove_admin(device, room_id, account_id, now))
            .await
            .map(scoped_operations_response)
    }

    /// P-SPACE-AUTHZ section 4: cuts the member's use of the latest role or
    /// permission change that took something of it, with one record in
    /// every channel where it writes; no operation when there is nothing to
    /// cut. Shown to `manage_roles` holders.
    pub async fn scoped_cut_member_use(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.cut_member_use(device, room_id, account_id, now)
        })
        .await
        .map(scoped_operations_response)
    }

    /// Owner-only; offers the Space to another current member (ADR 0063),
    /// signed by the account root, which `root_password` unlocks (or the
    /// platform user, without one). Nothing moves until the heir accepts.
    pub async fn scoped_offer_ownership(
        &self,
        space_id: String,
        account_id: String,
        root_password: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let root = self.unlock_title_root(root_password).await?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.offer_ownership(device, root.root(), room_id, account_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// The heir accepts the open offer `offer_id` (ADR 0063), signed by the
    /// account root as [`Self::scoped_offer_ownership`] is.
    pub async fn scoped_accept_ownership(
        &self,
        space_id: String,
        offer_id: String,
        root_password: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let offer_id = parse_scoped_operation_id(&offer_id)?;
        let root = self.unlock_title_root(root_password).await?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.accept_ownership(device, root.root(), room_id, offer_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// Withdraws, declines or steps back from the offer `offer_id` (ADR
    /// 0063), signed by the account root as [`Self::scoped_offer_ownership`]
    /// is.
    pub async fn scoped_close_ownership_offer(
        &self,
        space_id: String,
        offer_id: String,
        root_password: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let offer_id = parse_scoped_operation_id(&offer_id)?;
        let root = self.unlock_title_root(root_password).await?;
        let scoped = self.app.scoped_rooms();
        self.scoped_role_write(|device, now| {
            scoped.close_ownership_offer(device, root.root(), room_id, offer_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// The local account's root for a title record (ADR 0063 F7): the
    /// password ceremony the account backup uses.
    async fn unlock_title_root(
        &self,
        root_password: Option<String>,
    ) -> Result<hub_crypto::RootVaultSession, DesktopStateError> {
        let identity = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .ok_or(DesktopStateError::DeviceUnlock)?;
        self.unlock_backup_root(identity, root_password.map(zeroize::Zeroizing::new))
            .await
            .map_err(|_| DesktopStateError::DeviceUnlock)
    }

    /// The writes' shared order (see this module's own doc):
    /// `scoped_moderation.rs`'s own `scoped_moderation_write`, answering
    /// whatever `author` authored -- one operation id, or an unassignment's
    /// or Admin removal's several. `author` runs under `self.operations`
    /// with the unlocked device and the time read there. Shared with
    /// `scoped_channel_permissions.rs`, whose override write is a role
    /// manager's too.
    pub(super) async fn scoped_role_write<T>(
        &self,
        author: impl FnOnce(&DeviceKeyBundle, u64) -> Result<T, ScopedRoomError>,
    ) -> Result<T, DesktopStateError> {
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let clock = now_ms();
        let result = clock.map(|now| author(device.signing_device(), now));
        result?.map_err(map_scoped_room_error)
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::RoomId,
        room_scope::{
            RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind,
            derive_room_scope_generation_id, derive_room_scope_id,
        },
        room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
        room_scoped_operation::SignedRoomScopedOperation,
        wire::WireVersion,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::state::ScopedErrorKind;

    /// Every permission name, in the order the bridge carries them.
    const ALL_PERMISSIONS: [&str; 23] = [
        "add_reactions",
        "attach_files",
        "ban",
        "delete_others_messages",
        "edit_info",
        "install_app",
        "invite",
        "join_voice",
        "kick",
        "manage_channels",
        "manage_expressions",
        "manage_roles",
        "manage_sounds",
        "manage_space",
        "mirror_space",
        "moderate_messages",
        "pin_messages",
        "send_message",
        "speak",
        "stream",
        "unban",
        "use_soundboard",
        "view_channel",
    ];

    /// Mirrors `scoped_moderation.rs`'s own `ready_state` test-harness
    /// convention: a fresh account, no network. The returned directory owns
    /// the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn account_id_of(state: &DesktopState) -> String {
        let snapshot = serde_json::to_value(state.snapshot().unwrap()).unwrap();
        snapshot["account"]["accountId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `room_id`'s Space-governance scope as `state`'s own store holds it:
    /// `scoped_moderation.rs`'s own helper, copied rather than shared like
    /// every sibling test module's.
    fn space_scope_operations(
        state: &DesktopState,
        room_id: RoomId,
    ) -> Vec<SignedRoomScopedOperation> {
        let scope_id = derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
        .unwrap();
        let (frontier, _pages) = build_room_scope_frontier(scope_id, &[]).unwrap();
        let generation_id = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id,
            frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
        })
        .unwrap();
        state
            .app
            .store()
            .room_scoped_admission_operations(scope_id, generation_id, u64::MAX)
            .unwrap()
    }

    /// Carries `from`'s whole Space scope to `to`, as a session would, and
    /// requires nothing to be rejected.
    fn import_space_scope(from: &DesktopState, to: &DesktopState, space_id: &str) {
        let room_id = parse_scoped_room_id(space_id).unwrap();
        let report = to
            .app
            .scoped_rooms()
            .import_operations(room_id, space_scope_operations(from, room_id), Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    async fn owned_space(owner: &DesktopState) -> String {
        let created = owner
            .scoped_create_space("Roles Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        created["spaceId"].as_str().unwrap().to_owned()
    }

    /// Creates a Space as `owner` and joins `member` to it with no network:
    /// `scoped_moderation.rs`'s own harness -- the owner's invite, then the
    /// join the invite redemption's session exchange would run, through
    /// hub-app's own use cases. Returns the Space id.
    async fn space_with_member(owner: &DesktopState, member: &DesktopState) -> String {
        let space_id = owned_space(owner).await;
        let room_id = parse_scoped_room_id(&space_id).unwrap();
        let owner_rooms = owner.app.scoped_rooms();
        let member_rooms = member.app.scoped_rooms();
        let owner_authority = owner_rooms.local_account_authority(room_id).unwrap();
        let member_authority = member_rooms.local_account_authority(room_id).unwrap();
        member_rooms.register_account_authority(owner_authority);
        owner_rooms.register_account_authority(member_authority);

        let member_account_id = parse_scoped_account_id(&account_id_of(member)).unwrap();
        let owner_device = owner
            .app
            .unlock_local_device_platform_user()
            .await
            .expect("unlock the owner's device");
        let invited = owner_rooms.invite(
            owner_device.signing_device(),
            room_id,
            member_account_id,
            now_ms().unwrap(),
        );
        owner_device.lock();
        let ticket = invited.unwrap();
        import_space_scope(owner, member, &space_id);

        let device = member
            .app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let now = now_ms().unwrap();
        let joined = member_rooms
            .request_join(device.signing_device(), &ticket, now)
            .and_then(|request| {
                member_rooms.accept_join(device.signing_device(), &ticket, request, now)
            });
        device.lock();
        let acceptance = joined.unwrap();
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .unwrap();
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        space_id
    }

    fn permissions(names: &[&str]) -> Vec<String> {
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

    async fn roles_of(state: &DesktopState, space_id: &str) -> Value {
        let roles = state.scoped_space_roles(space_id.to_owned()).await.unwrap();
        serde_json::to_value(roles).unwrap()["roles"].clone()
    }

    async fn member_row(state: &DesktopState, space_id: &str, account_id: &str) -> Value {
        let members = state
            .scoped_space_members_page(space_id.to_owned(), None, 500)
            .await
            .unwrap();
        let members = serde_json::to_value(members).unwrap();
        members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|member| member["accountId"] == account_id)
            .cloned()
            .expect("the account is a listed member")
    }

    async fn space_summary(state: &DesktopState, space_id: &str) -> Value {
        let listed = serde_json::to_value(state.scoped_list_spaces().await.unwrap()).unwrap();
        listed["spaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|space| space["spaceId"] == space_id)
            .cloned()
            .expect("the Space is listed")
    }

    async fn define(state: &DesktopState, space_id: &str, name: &str, bits: &[&str]) -> String {
        let defined = state
            .scoped_define_role(
                space_id.to_owned(),
                name.to_owned(),
                permissions(bits),
                None,
                None,
                false,
            )
            .await
            .unwrap();
        serde_json::to_value(defined).unwrap()["roleId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn permission_names_cover_every_assignable_bit_once_in_ascending_order() {
        let names: Vec<&str> = SCOPED_PERMISSION_NAMES
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(names, ALL_PERMISSIONS);
        let mut union = RoomPermissions::NONE;
        for (_, permission) in SCOPED_PERMISSION_NAMES {
            assert!(!union.contains(permission), "a bit is named twice");
            union = union.union(permission);
        }
        assert_eq!(union, RoomPermissions::ALL_ASSIGNABLE);
        assert_eq!(
            scoped_permission_names(RoomPermissions::ALL_ASSIGNABLE),
            ALL_PERMISSIONS
        );
        assert!(scoped_permission_names(RoomPermissions::NONE).is_empty());
    }

    #[test]
    fn permission_lists_parse_only_known_names_in_ascending_order() {
        assert_eq!(
            parse_scoped_permissions(&permissions(&["ban", "kick"])).unwrap(),
            RoomPermissions::BAN.union(RoomPermissions::KICK)
        );
        assert_eq!(
            parse_scoped_permissions(&[]).unwrap(),
            RoomPermissions::NONE
        );
        assert_eq!(
            parse_scoped_permissions(&permissions(&ALL_PERMISSIONS)).unwrap(),
            RoomPermissions::ALL_ASSIGNABLE
        );
        for refused in [
            permissions(&["kick", "ban"]),
            permissions(&["kick", "kick"]),
            permissions(&["administrator"]),
            permissions(&["Kick"]),
            permissions(&[""]),
        ] {
            assert!(
                matches!(
                    parse_scoped_permissions(&refused),
                    Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
                ),
                "{refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_role_is_defined_updated_and_deleted_through_the_role_list() {
        let (_directory, owner) = ready_state().await;
        let space_id = owned_space(&owner).await;
        assert_eq!(roles_of(&owner, &space_id).await, json!([]));

        let role_id = define(&owner, &space_id, "Moderators", &["ban", "kick"]).await;
        assert_eq!(role_id.len(), 64);
        assert_eq!(
            roles_of(&owner, &space_id).await,
            json!([{
                "roleId": role_id,
                "name": "Moderators",
                "permissions": ["ban", "kick"],
                "color": null,
                "badge": null,
                "hoist": false,
                "memberCount": 0,
            }])
        );

        let updated = owner
            .scoped_update_role(
                space_id.clone(),
                role_id.clone(),
                "Helpers".to_owned(),
                permissions(&["delete_others_messages", "kick"]),
                None,
                None,
                false,
            )
            .await
            .unwrap();
        let updated = serde_json::to_value(updated).unwrap();
        assert_eq!(updated["operationId"].as_str().unwrap().len(), 64);
        assert_eq!(
            roles_of(&owner, &space_id).await,
            json!([{
                "roleId": role_id,
                "name": "Helpers",
                "permissions": ["delete_others_messages", "kick"],
                "color": null,
                "badge": null,
                "hoist": false,
                "memberCount": 0,
            }])
        );

        let deleted = owner
            .scoped_delete_role(space_id.clone(), role_id.clone())
            .await
            .unwrap();
        let deleted = serde_json::to_value(deleted).unwrap();
        assert_eq!(deleted["operationId"].as_str().unwrap().len(), 64);
        assert_eq!(roles_of(&owner, &space_id).await, json!([]));

        assert_refused(
            owner
                .scoped_update_role(
                    space_id.clone(),
                    role_id.clone(),
                    "Again".to_owned(),
                    Vec::new(),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::NotFound,
        );
        assert_refused(
            owner.scoped_delete_role(space_id, role_id).await,
            ScopedErrorKind::NotFound,
        );
    }

    #[tokio::test]
    async fn an_assigned_role_shows_on_the_member_row_until_it_is_unassigned() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let role_id = define(&owner, &space_id, "Moderators", &["kick"]).await;
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["roleIds"], json!([]));
        assert_eq!(row["isAdmin"], false);

        let assigned = owner
            .scoped_assign_role(space_id.clone(), role_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let assigned = serde_json::to_value(assigned).unwrap();
        assert_eq!(assigned["operationId"].as_str().unwrap().len(), 64);
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["roleIds"], json!([role_id]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 1);

        // The member's own device, once the assignment reaches it, holds the
        // role's bit beside the Space's default ones.
        import_space_scope(&owner, &member, &space_id);
        let summary = space_summary(&member, &space_id).await;
        assert_eq!(
            summary["permissions"],
            json!([
                "add_reactions",
                "attach_files",
                "join_voice",
                "kick",
                "send_message",
                "speak",
                "stream",
                "use_soundboard",
                "view_channel"
            ])
        );
        assert_eq!(summary["isAdmin"], false);

        assert_refused(
            owner
                .scoped_assign_role(space_id.clone(), role_id.clone(), member_account_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );
        owner
            .scoped_assign_role(space_id.clone(), role_id.clone(), owner_account_id.clone())
            .await
            .unwrap();
        let row = member_row(&owner, &space_id, &owner_account_id).await;
        assert_eq!(row["isOwner"], true);
        assert_eq!(row["roleIds"], json!([role_id]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 2);
        assert_eq!(
            space_summary(&owner, &space_id).await["permissions"],
            json!(ALL_PERMISSIONS)
        );
        owner
            .scoped_unassign_role(space_id.clone(), role_id.clone(), owner_account_id.clone())
            .await
            .unwrap();
        let row = member_row(&owner, &space_id, &owner_account_id).await;
        assert_eq!(row["roleIds"], json!([]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 1);
        assert_refused(
            owner
                .scoped_assign_role(space_id.clone(), role_id.clone(), "5a".repeat(32))
                .await,
            ScopedErrorKind::NotMember,
        );

        let unassigned = owner
            .scoped_unassign_role(space_id.clone(), role_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let unassigned = serde_json::to_value(unassigned).unwrap();
        let operation_ids = unassigned["operationIds"].as_array().unwrap();
        assert!(!operation_ids.is_empty());
        for operation_id in operation_ids {
            assert_eq!(operation_id.as_str().unwrap().len(), 64);
        }
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["roleIds"], json!([]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 0);

        assert_refused(
            owner
                .scoped_unassign_role(space_id, role_id, member_account_id)
                .await,
            ScopedErrorKind::NotFound,
        );
    }

    #[tokio::test]
    async fn only_the_owner_appoints_and_removes_an_admin() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let role_id = define(&owner, &space_id, "Moderators", &["kick"]).await;

        let appointed = owner
            .scoped_appoint_admin(space_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let appointed = serde_json::to_value(appointed).unwrap();
        assert_eq!(appointed["operationId"].as_str().unwrap().len(), 64);
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["isAdmin"], true);
        assert_eq!(row["isOwner"], false);

        // The Admin's own device, once the appointment reaches it, holds every
        // assignable bit -- and still may not appoint anyone.
        import_space_scope(&owner, &member, &space_id);
        let summary = space_summary(&member, &space_id).await;
        assert_eq!(summary["isAdmin"], true);
        assert_eq!(summary["permissions"], json!(ALL_PERMISSIONS));
        assert_refused(
            member
                .scoped_appoint_admin(space_id.clone(), owner_account_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );

        assert_refused(
            owner
                .scoped_appoint_admin(space_id.clone(), member_account_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            owner
                .scoped_appoint_admin(space_id.clone(), owner_account_id)
                .await,
            ScopedErrorKind::Rejected,
        );
        owner
            .scoped_assign_role(space_id.clone(), role_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["isAdmin"], true);
        assert_eq!(row["roleIds"], json!([role_id]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 1);
        assert_refused(
            member
                .scoped_remove_admin(space_id.clone(), member_account_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );

        let removed = owner
            .scoped_remove_admin(space_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let removed = serde_json::to_value(removed).unwrap();
        assert!(!removed["operationIds"].as_array().unwrap().is_empty());
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["isAdmin"], false);
        assert_eq!(row["roleIds"], json!([role_id]));
        assert_eq!(roles_of(&owner, &space_id).await[0]["memberCount"], 1);

        import_space_scope(&owner, &member, &space_id);
        let summary = space_summary(&member, &space_id).await;
        assert_eq!(summary["isAdmin"], false);
        assert_eq!(
            summary["permissions"],
            json!([
                "add_reactions",
                "attach_files",
                "join_voice",
                "kick",
                "send_message",
                "speak",
                "stream",
                "use_soundboard",
                "view_channel"
            ])
        );
        let row = member_row(&member, &space_id, &member_account_id).await;
        assert_eq!(row["roleIds"], json!([role_id]));

        assert_refused(
            owner
                .scoped_remove_admin(space_id.clone(), member_account_id)
                .await,
            ScopedErrorKind::NotFound,
        );
        assert_refused(
            owner.scoped_appoint_admin(space_id, "5a".repeat(32)).await,
            ScopedErrorKind::NotMember,
        );
    }

    /// ADR 0063: the owner offers the Space to a member, which accepts and
    /// every list then shows as the owner; each refusal maps to its kind --
    /// the old owner offering again or a member offering
    /// (`scoped_ownership_offer_not_owner`), an offer to oneself
    /// (`scoped_ownership_offer_self`), an heir that is no member
    /// (`scoped_not_member`) and malformed ids (`scoped_invalid_input`). The
    /// account root unlocks through the platform user, as these accounts were
    /// made.
    #[tokio::test]
    async fn the_owner_hands_the_space_over_and_each_refusal_maps_to_its_kind() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;

        for (state, space, account, kind) in [
            (
                &owner,
                space_id.clone(),
                owner_account_id.clone(),
                ScopedErrorKind::OwnershipOfferSelf,
            ),
            (
                &owner,
                space_id.clone(),
                "5a".repeat(32),
                ScopedErrorKind::NotMember,
            ),
            (
                &member,
                space_id.clone(),
                owner_account_id.clone(),
                ScopedErrorKind::OwnershipOfferNotOwner,
            ),
            (
                &owner,
                "short".to_owned(),
                member_account_id.clone(),
                ScopedErrorKind::InvalidInput,
            ),
            (
                &owner,
                space_id.clone(),
                "B".repeat(64),
                ScopedErrorKind::InvalidInput,
            ),
        ] {
            assert_refused(
                state.scoped_offer_ownership(space, account, None).await,
                kind,
            );
        }

        let offered = owner
            .scoped_offer_ownership(space_id.clone(), member_account_id.clone(), None)
            .await
            .unwrap();
        let offered = serde_json::to_value(offered).unwrap();
        let offer_id = offered["operationId"].as_str().unwrap().to_owned();
        assert_eq!(offer_id.len(), 64);
        import_space_scope(&owner, &member, &space_id);
        let accepted = member
            .scoped_accept_ownership(space_id.clone(), offer_id, None)
            .await
            .unwrap();
        let accepted = serde_json::to_value(accepted).unwrap();
        assert_eq!(accepted["operationId"].as_str().unwrap().len(), 64);
        let summary = space_summary(&member, &space_id).await;
        assert_eq!(summary["isOwner"], true);
        assert_eq!(summary["permissions"], json!(ALL_PERMISSIONS));
        import_space_scope(&member, &owner, &space_id);
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["isOwner"], true);
        let row = member_row(&owner, &space_id, &owner_account_id).await;
        assert_eq!(row["isOwner"], false);
        let summary = space_summary(&owner, &space_id).await;
        assert_eq!(summary["isOwner"], false);
        assert_eq!(summary["ownerAccountId"], member_account_id.as_str());
        assert_refused(
            owner
                .scoped_offer_ownership(space_id.clone(), member_account_id.clone(), None)
                .await,
            ScopedErrorKind::OwnershipOfferNotOwner,
        );
        assert_refused(
            owner
                .scoped_appoint_admin(space_id.clone(), member_account_id)
                .await,
            ScopedErrorKind::Rejected,
        );
        let appointed = member
            .scoped_appoint_admin(space_id, owner_account_id)
            .await
            .unwrap();
        let appointed = serde_json::to_value(appointed).unwrap();
        assert_eq!(appointed["operationId"].as_str().unwrap().len(), 64);
    }

    #[tokio::test]
    async fn the_space_summary_states_the_local_accounts_own_permissions() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;

        let owner_summary = space_summary(&owner, &space_id).await;
        assert_eq!(owner_summary["permissions"], json!(ALL_PERMISSIONS));
        assert_eq!(owner_summary["isAdmin"], false);
        let member_summary = space_summary(&member, &space_id).await;
        assert_eq!(
            member_summary["permissions"],
            json!([
                "add_reactions",
                "attach_files",
                "join_voice",
                "send_message",
                "speak",
                "stream",
                "use_soundboard",
                "view_channel"
            ])
        );
        assert_eq!(member_summary["isAdmin"], false);
    }

    #[tokio::test]
    async fn a_member_without_manage_roles_is_refused_as_rejected() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let role_id = define(&owner, &space_id, "Moderators", &["kick"]).await;
        import_space_scope(&owner, &member, &space_id);
        assert_eq!(roles_of(&member, &space_id).await[0]["roleId"], role_id);

        assert_refused(
            member
                .scoped_define_role(
                    space_id.clone(),
                    "Mine".to_owned(),
                    permissions(&["kick"]),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_update_role(
                    space_id.clone(),
                    role_id.clone(),
                    "Renamed".to_owned(),
                    permissions(&["kick"]),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_delete_role(space_id.clone(), role_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_assign_role(space_id.clone(), role_id, member_account_id)
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_remove_admin(space_id.clone(), owner_account_id)
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_eq!(roles_of(&owner, &space_id).await[0]["name"], "Moderators");
    }

    #[tokio::test]
    async fn a_non_member_cannot_list_roles() {
        let (_directory, state) = ready_state().await;
        assert_refused(
            state.scoped_space_roles("a".repeat(64)).await,
            ScopedErrorKind::NotMember,
        );
    }

    /// Test round 1, T10: a role's colour, badge and hoist cross the bridge
    /// both ways; an update stating none clears them, and a colour past
    /// `0xFFFFFF` or a badge that is no kebab-case ASCII icon id is refused
    /// as `scoped_invalid_input` before anything is signed.
    #[tokio::test]
    async fn a_role_look_crosses_the_bridge_and_bad_looks_are_invalid_input() {
        let (_directory, owner) = ready_state().await;
        let space_id = owned_space(&owner).await;
        let defined = owner
            .scoped_define_role(
                space_id.clone(),
                "Guards".to_owned(),
                permissions(&["kick"]),
                Some(0x3498DB),
                Some("crossed-swords".to_owned()),
                true,
            )
            .await
            .unwrap();
        let role_id = serde_json::to_value(defined).unwrap()["roleId"]
            .as_str()
            .unwrap()
            .to_owned();
        let role = roles_of(&owner, &space_id).await[0].clone();
        assert_eq!(role["roleId"], role_id.as_str());
        assert_eq!(role["color"], 0x3498DB);
        assert_eq!(role["badge"], "crossed-swords");
        assert_eq!(role["hoist"], true);

        owner
            .scoped_update_role(
                space_id.clone(),
                role_id.clone(),
                "Guards".to_owned(),
                permissions(&["kick"]),
                Some(0xFF_FFFF),
                None,
                false,
            )
            .await
            .unwrap();
        let role = roles_of(&owner, &space_id).await[0].clone();
        assert_eq!(role["color"], 0xFF_FFFF);
        assert_eq!(role["badge"], Value::Null);
        assert_eq!(role["hoist"], false);

        for (color, badge) in [
            (Some(0x100_0000), None),
            (Some(u32::MAX), None),
            (None, Some("Crossed-Swords")),
            (None, Some("crossed_swords")),
            (None, Some("-crown")),
            (None, Some("crown-")),
            (None, Some("")),
            (None, Some("kil\u{131}\u{e7}")),
        ] {
            let badge = badge.map(str::to_owned);
            assert_refused(
                owner
                    .scoped_define_role(
                        space_id.clone(),
                        "Bad".to_owned(),
                        Vec::new(),
                        color,
                        badge.clone(),
                        false,
                    )
                    .await,
                ScopedErrorKind::InvalidInput,
            );
            assert_refused(
                owner
                    .scoped_update_role(
                        space_id.clone(),
                        role_id.clone(),
                        "Guards".to_owned(),
                        permissions(&["kick"]),
                        color,
                        badge,
                        true,
                    )
                    .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        assert_refused(
            owner
                .scoped_define_role(
                    space_id.clone(),
                    "Bad".to_owned(),
                    Vec::new(),
                    None,
                    Some("b".repeat(49)),
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        let roles = roles_of(&owner, &space_id).await;
        assert_eq!(roles.as_array().unwrap().len(), 1);
        assert_eq!(roles[0]["color"], 0xFF_FFFF);
    }

    /// Test round 1, T10: a member row lists its roles in the role list's
    /// order, the first defined highest, whatever order they were assigned
    /// in, so its first role id is its top role and the first of them the
    /// role list marks hoisted is the group the member list shows it in.
    #[tokio::test]
    async fn a_member_row_lists_its_roles_in_role_order() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let mut defined = Vec::new();
        for (name, hoist) in [("First", false), ("Second", true), ("Third", true)] {
            let role = owner
                .scoped_define_role(
                    space_id.clone(),
                    name.to_owned(),
                    Vec::new(),
                    None,
                    None,
                    hoist,
                )
                .await
                .unwrap();
            let role_id = serde_json::to_value(role).unwrap()["roleId"]
                .as_str()
                .unwrap()
                .to_owned();
            defined.push(role_id);
        }
        for role_id in defined.iter().rev() {
            owner
                .scoped_assign_role(space_id.clone(), role_id.clone(), member_account_id.clone())
                .await
                .unwrap();
        }
        let roles = roles_of(&owner, &space_id).await;
        let listed: Vec<&str> = roles
            .as_array()
            .unwrap()
            .iter()
            .map(|role| role["roleId"].as_str().unwrap())
            .collect();
        assert_eq!(listed, defined);
        let row = member_row(&owner, &space_id, &member_account_id).await;
        assert_eq!(row["roleIds"], json!(defined));
        let hoisted = row["roleIds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role_id| {
                roles
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|role| role["roleId"] == **role_id && role["hoist"] == true)
            })
            .cloned();
        assert_eq!(hoisted, Some(json!(defined[1])));
    }

    #[tokio::test]
    async fn bad_role_input_is_rejected_as_invalid_input() {
        let (_directory, state) = ready_state().await;
        let space_id = owned_space(&state).await;
        let valid = "a".repeat(64);

        assert_refused(
            state.scoped_space_roles("G".repeat(64)).await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_define_role(
                    "not-a-space".to_owned(),
                    "Role".to_owned(),
                    Vec::new(),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_define_role(
                    space_id.clone(),
                    "Role".to_owned(),
                    permissions(&["kick", "ban"]),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_define_role(
                    space_id.clone(),
                    "Role".to_owned(),
                    permissions(&["administrator"]),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        // A name over a channel name's 100-byte bound.
        assert_refused(
            state
                .scoped_define_role(
                    space_id.clone(),
                    "r".repeat(101),
                    Vec::new(),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_update_role(
                    space_id.clone(),
                    "short".to_owned(),
                    "Role".to_owned(),
                    Vec::new(),
                    None,
                    None,
                    false,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_delete_role(space_id.clone(), "A".repeat(64))
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_assign_role(space_id.clone(), valid.clone(), "short".to_owned())
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_unassign_role(space_id.clone(), "x".repeat(64), valid.clone())
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_appoint_admin(space_id.clone(), "B".repeat(64))
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state.scoped_remove_admin("short".to_owned(), valid).await,
            ScopedErrorKind::InvalidInput,
        );
        assert_eq!(roles_of(&state, &space_id).await, json!([]));
    }
}
