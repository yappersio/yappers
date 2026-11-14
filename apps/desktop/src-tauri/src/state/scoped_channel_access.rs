//! Scoped-room desktop commands' state methods for a channel's access list
//! (ADR 0055 plan slice S36c, owner decisions 32 and 34): the live grants of
//! one channel, a grant to a member, a role or everyone in read-write or
//! read-only mode, and a grant's revocation -- beside `scoped_roles.rs`
//! rather than folded into it. Also owns the access choice
//! `scoped_spaces.rs`'s `scoped_create_channel` takes and the channel mode
//! its channel list states.
//!
//! Reuses `scoped_spaces.rs`'s id parsers and its `ScopedRoomError`/
//! `ScopedProjectionError` mapping, and adds no mapping of its own:
//! `scoped_room_error_kind` already buckets every refusal these use cases
//! raise. A grant that is not there to revoke (`ChannelAccessGrantNotFound`)
//! or a role grantee that does not stand (`RoleNotFound`) is
//! `scoped_not_found`; every refusal the Space's rules decide -- no
//! `manage_channels`, a grantee already granted there, whatever its mode --
//! is `scoped_rejected`; a local account or member grantee that is no
//! (current) member is `scoped_not_member`; and an account that does not
//! read the channel is `scoped_no_channel_access`.
//!
//! # Grantees, modes and history on the bridge
//!
//! A grantee crosses as `{kind: "member", accountId, membershipOperationId}`
//! -- the member's current membership incarnation, as its member row states
//! it -- `{kind: "role", roleId}` or `{kind: "everyone"}`, and a mode as
//! `"read_write"` or `"read_only"`. A channel is private while no live grant
//! to everyone stands in it. Creating one takes an access choice: open (a
//! read-write grant to everyone), private (read-write grants to the chosen
//! members and roles) or announcement (a read-only grant to everyone plus
//! read-write grants to the chosen writers). A private or announcement
//! choice naming everyone is `scoped_invalid_input`; one naming the creator
//! is `scoped_rejected`, since the creator's own read-write grant is always
//! authored first and a grantee is granted once. A grant also takes an
//! explicit `history` -- `"all_retained"`, `"from_grant"`, or absent for the
//! Space's own history policy (ADR 0055 plan slice S35d, owner decision 55;
//! `state/scoped_space_settings.rs`'s own `parse_history_policy_wire_string`,
//! shared rather than duplicated here).
//!
//! Every write keeps `scoped_roles.rs`'s own order -- ids, grantee, mode and
//! history parsed first, the device unlocked with no lock held, the binding
//! checked under `self.operations` -- and reads the clock only after that,
//! under the lock its commit runs under.

use hub_app::ScopedRoomError;
use hub_core::room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode};
use hub_crypto::DeviceKeyBundle;
use serde::{Deserialize, Serialize};

use super::scoped_space_settings::{ScopedOperationResponse, parse_history_policy_wire_string};
use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_account_id,
    parse_scoped_channel_id, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
    scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

// -- Input types --

/// A channel access grantee as the frontend names one (see this module's
/// own doc); every id is parsed before anything is unlocked or signed.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ScopedChannelGranteeInput {
    Member {
        account_id: String,
        membership_operation_id: String,
    },
    Role {
        role_id: String,
    },
    Everyone,
}

/// Who may read and write a channel being created (ADR 0055 owner
/// decisions 32 and 34); see this module's own doc. `grantees` and
/// `writers` name members and roles only.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ScopedChannelAccessChoice {
    Open,
    Private {
        grantees: Vec<ScopedChannelGranteeInput>,
    },
    Announcement {
        writers: Vec<ScopedChannelGranteeInput>,
    },
}

fn parse_scoped_channel_grantee(
    grantee: &ScopedChannelGranteeInput,
) -> Result<RoomChannelAccessGrantee, DesktopStateError> {
    Ok(match grantee {
        ScopedChannelGranteeInput::Member {
            account_id,
            membership_operation_id,
        } => RoomChannelAccessGrantee::Member {
            account_id: parse_scoped_account_id(account_id)?,
            membership_operation_id: parse_scoped_operation_id(membership_operation_id)?,
        },
        ScopedChannelGranteeInput::Role { role_id } => RoomChannelAccessGrantee::Role {
            role_id: parse_scoped_operation_id(role_id)?,
        },
        ScopedChannelGranteeInput::Everyone => RoomChannelAccessGrantee::Everyone,
    })
}

fn parse_scoped_channel_mode(value: &str) -> Result<RoomChannelAccessMode, DesktopStateError> {
    match value {
        "read_write" => Ok(RoomChannelAccessMode::READ_WRITE),
        "read_only" => Ok(RoomChannelAccessMode::READ_ONLY),
        _ => Err(scoped_invalid_input()),
    }
}

/// Read-write grants to `grantees`, which name members and roles only.
fn parse_scoped_read_write_grantees(
    grantees: &[ScopedChannelGranteeInput],
) -> Result<Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)>, DesktopStateError> {
    grantees
        .iter()
        .map(|grantee| match parse_scoped_channel_grantee(grantee)? {
            RoomChannelAccessGrantee::Everyone => Err(scoped_invalid_input()),
            parsed => Ok((parsed, RoomChannelAccessMode::READ_WRITE)),
        })
        .collect()
}

/// The access list `choice` states beside the creator's own grant, in the
/// order `ScopedRoomUseCases::create_channel_with_access` takes it.
pub(super) fn parse_scoped_channel_access_choice(
    choice: &ScopedChannelAccessChoice,
) -> Result<Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)>, DesktopStateError> {
    match choice {
        ScopedChannelAccessChoice::Open => Ok(vec![(
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
        )]),
        ScopedChannelAccessChoice::Private { grantees } => {
            parse_scoped_read_write_grantees(grantees)
        }
        ScopedChannelAccessChoice::Announcement { writers } => {
            let mut access = vec![(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_ONLY,
            )];
            access.extend(parse_scoped_read_write_grantees(writers)?);
            Ok(access)
        }
    }
}

// -- Response DTOs --

/// How an account may use a channel, by its stable wire name.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ScopedChannelModeDto {
    ReadWrite,
    ReadOnly,
}

/// `RoomChannelAccessMode` decodes from the wire only through its own two
/// named consts (`hub_core::room_scoped_control`'s `closed_kind!` macro
/// rejects anything else at `Deserialize`), as `scoped_space_settings.rs`'s
/// `join_policy_wire_string` states for the join policy.
pub(super) fn scoped_channel_mode_dto(mode: RoomChannelAccessMode) -> ScopedChannelModeDto {
    if mode == RoomChannelAccessMode::READ_WRITE {
        ScopedChannelModeDto::ReadWrite
    } else if mode == RoomChannelAccessMode::READ_ONLY {
        ScopedChannelModeDto::ReadOnly
    } else {
        unreachable!("closed channel access mode")
    }
}

/// Mirrors `channel_access_grants`: the channel's live grants, in ascending
/// grant id order.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedChannelAccessResponse {
    grants: Vec<ScopedChannelAccessGrantDto>,
}

/// `grant_id` is the grant's own operation id, the one a revocation names.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedChannelAccessGrantDto {
    grant_id: String,
    grantee: ScopedChannelGranteeDto,
    mode: ScopedChannelModeDto,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum ScopedChannelGranteeDto {
    Member {
        account_id: String,
        membership_operation_id: String,
    },
    Role {
        role_id: String,
    },
    Everyone,
}

fn scoped_channel_grantee_dto(grantee: RoomChannelAccessGrantee) -> ScopedChannelGranteeDto {
    match grantee {
        RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id,
        } => ScopedChannelGranteeDto::Member {
            account_id: encode_id(account_id.as_bytes()),
            membership_operation_id: encode_id(membership_operation_id.as_bytes()),
        },
        RoomChannelAccessGrantee::Role { role_id } => ScopedChannelGranteeDto::Role {
            role_id: encode_id(role_id.as_bytes()),
        },
        RoomChannelAccessGrantee::Everyone => ScopedChannelGranteeDto::Everyone,
    }
}

impl DesktopState {
    /// Needs `manage_channels` and access to the channel; signs nothing, so
    /// this never unlocks the device (ADR 0055 plan slice S36c).
    pub async fn scoped_channel_access(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedChannelAccessResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let grants = self
            .app
            .scoped_rooms()
            .channel_access_grants(room_id, channel_id)
            .map_err(map_scoped_projection_error)?;
        Ok(ScopedChannelAccessResponse {
            grants: grants
                .into_iter()
                .map(|(grant_id, (grantee, mode))| ScopedChannelAccessGrantDto {
                    grant_id: encode_id(grant_id.as_bytes()),
                    grantee: scoped_channel_grantee_dto(grantee),
                    mode: scoped_channel_mode_dto(mode),
                })
                .collect(),
        })
    }

    /// Needs `manage_channels` and access to the channel; a grantee a live
    /// grant already names there is refused whatever its mode, since a mode
    /// changes by revoking the grant and granting again. `history` is one of
    /// `"all_retained"`/`"from_grant"`, or `None` for the Space's own history
    /// policy (ADR 0055 plan slice S35d, owner decision 55). Answers the
    /// grant's own operation id (ADR 0055 plan slice S36c).
    pub async fn scoped_grant_channel_access(
        &self,
        space_id: String,
        channel_id: String,
        grantee: ScopedChannelGranteeInput,
        mode: String,
        history: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let grantee = parse_scoped_channel_grantee(&grantee)?;
        let mode = parse_scoped_channel_mode(&mode)?;
        let history = history
            .as_deref()
            .map(parse_history_policy_wire_string)
            .transpose()?;
        let scoped = self.app.scoped_rooms();
        self.scoped_channel_access_write(|device, now| {
            scoped.grant_channel_access_with_history(
                device, room_id, channel_id, grantee, mode, history, now,
            )
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// Needs `manage_channels` and access to the channel; the grant must be
    /// live there (ADR 0055 plan slice S36c).
    pub async fn scoped_revoke_channel_access(
        &self,
        space_id: String,
        channel_id: String,
        grant_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let grant_id = parse_scoped_operation_id(&grant_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_channel_access_write(|device, now| {
            scoped.revoke_channel_access(device, room_id, channel_id, grant_id, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    pub async fn scoped_replace_channel_access(
        &self,
        space_id: String,
        channel_id: String,
        grant_id: String,
        mode: String,
        history: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let grant_id = parse_scoped_operation_id(&grant_id)?;
        let mode = parse_scoped_channel_mode(&mode)?;
        let history = history
            .as_deref()
            .map(parse_history_policy_wire_string)
            .transpose()?;
        let scoped = self.app.scoped_rooms();
        self.scoped_channel_access_write(|device, now| {
            scoped.replace_channel_access(device, room_id, channel_id, grant_id, mode, history, now)
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// The writes' shared order (see this module's own doc):
    /// `scoped_roles.rs`'s own `scoped_role_write`. `author` runs under
    /// `self.operations` with the unlocked device and the time read there.
    async fn scoped_channel_access_write<T>(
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
        ids::{RoomChannelId, RoomId},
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

    /// Mirrors `scoped_roles.rs`'s own `ready_state` test-harness convention:
    /// a fresh account, no network. The returned directory owns the
    /// vault/store files and must outlive `state`.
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

    /// `room_id`'s Space-governance scope, or `channel_id`'s authority scope,
    /// as `state`'s own store holds it: `scoped_roles.rs`'s own helper,
    /// copied rather than shared like every sibling test module's, and
    /// widened to a channel's scope.
    fn scope_operations(
        state: &DesktopState,
        room_id: RoomId,
        channel_id: Option<RoomChannelId>,
    ) -> Vec<SignedRoomScopedOperation> {
        let kind = if channel_id.is_some() {
            RoomScopeKind::CHANNEL_AUTHORITY
        } else {
            RoomScopeKind::SPACE_GOVERNANCE
        };
        let scope_id = derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind,
            room_id,
            channel_id,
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

    /// Carries `from`'s whole Space scope, or its whole authority scope of
    /// `channel_id`, to `to`, as a session would, and requires nothing to be
    /// rejected.
    fn import_scope(
        from: &DesktopState,
        to: &DesktopState,
        space_id: &str,
        channel_id: Option<&str>,
    ) {
        let room_id = parse_scoped_room_id(space_id).unwrap();
        let channel_id = channel_id.map(|channel_id| parse_scoped_channel_id(channel_id).unwrap());
        let report = to
            .app
            .scoped_rooms()
            .import_operations(
                room_id,
                scope_operations(from, room_id, channel_id),
                Vec::new(),
            )
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    async fn owned_space(owner: &DesktopState) -> String {
        let created = owner
            .scoped_create_space("Access Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        created["spaceId"].as_str().unwrap().to_owned()
    }

    /// Creates a Space as `owner` and joins `member` to it with no network:
    /// `scoped_roles.rs`'s own harness. Returns the Space id.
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
        import_scope(owner, member, &space_id, None);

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

    /// `account_id` as a member grantee, under the membership incarnation
    /// `state`'s member list states for it.
    async fn member_grantee(
        state: &DesktopState,
        space_id: &str,
        account_id: &str,
    ) -> ScopedChannelGranteeInput {
        let members = state
            .scoped_space_members_page(space_id.to_owned(), None, 500)
            .await
            .unwrap();
        let members = serde_json::to_value(members).unwrap();
        let row = members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|member| member["accountId"] == account_id)
            .cloned()
            .expect("the account is a listed member");
        ScopedChannelGranteeInput::Member {
            account_id: account_id.to_owned(),
            membership_operation_id: row["membershipOperationId"].as_str().unwrap().to_owned(),
        }
    }

    async fn create_channel(
        state: &DesktopState,
        space_id: &str,
        name: &str,
        access: ScopedChannelAccessChoice,
    ) -> String {
        let created = state
            .scoped_create_channel(space_id.to_owned(), name.to_owned(), access, None)
            .await
            .unwrap();
        serde_json::to_value(created).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn define_role(
        state: &DesktopState,
        space_id: &str,
        name: &str,
        bits: &[&str],
    ) -> String {
        let permissions = bits.iter().map(|bit| (*bit).to_owned()).collect();
        let defined = state
            .scoped_define_role(
                space_id.to_owned(),
                name.to_owned(),
                permissions,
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

    fn private_to(grantees: Vec<ScopedChannelGranteeInput>) -> ScopedChannelAccessChoice {
        ScopedChannelAccessChoice::Private { grantees }
    }

    fn announcement_by(writers: Vec<ScopedChannelGranteeInput>) -> ScopedChannelAccessChoice {
        ScopedChannelAccessChoice::Announcement { writers }
    }

    /// `channel_id`'s row in `state`'s channel list, if it is listed.
    async fn channel_row(state: &DesktopState, space_id: &str, channel_id: &str) -> Option<Value> {
        let channels = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match state.scoped_space_channels(space_id.to_owned()).await {
                    Err(DesktopStateError::Scoped(ScopedErrorKind::Busy)) => {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    result => break result.unwrap(),
                }
            }
        })
        .await
        .unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        channels["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|channel| channel["channelId"] == channel_id)
            .cloned()
    }

    async fn channel_count(state: &DesktopState, space_id: &str) -> usize {
        let channels = state
            .scoped_space_channels(space_id.to_owned())
            .await
            .unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        channels["channels"].as_array().unwrap().len()
    }

    async fn grants_of(state: &DesktopState, space_id: &str, channel_id: &str) -> Vec<Value> {
        let access = state
            .scoped_channel_access(space_id.to_owned(), channel_id.to_owned())
            .await
            .unwrap();
        serde_json::to_value(access).unwrap()["grants"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn operation_id_of<T: Serialize>(response: T) -> String {
        serde_json::to_value(response).unwrap()["operationId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn each_access_choice_lists_its_mode_and_privacy() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let grantee = member_grantee(&owner, &space_id, &member_account_id).await;

        let open = ScopedChannelAccessChoice::Open;
        let open = create_channel(&owner, &space_id, "general", open).await;
        let staff = create_channel(&owner, &space_id, "staff", private_to(vec![grantee])).await;
        let hidden = create_channel(&owner, &space_id, "owners", private_to(Vec::new())).await;
        let news = create_channel(&owner, &space_id, "news", announcement_by(Vec::new())).await;

        // The owner reads and writes every channel.
        for (channel_id, is_private) in [
            (&open, false),
            (&staff, true),
            (&hidden, true),
            (&news, false),
        ] {
            let row = channel_row(&owner, &space_id, channel_id)
                .await
                .expect("the owner lists every channel");
            assert_eq!(row["mode"], "read_write");
            assert_eq!(row["isPrivate"], is_private);
        }

        // Public channel bindings depend on the Space-line root announcement.
        import_scope(&owner, &member, &space_id, None);
        for channel_id in [&open, &staff, &hidden, &news] {
            import_scope(&owner, &member, &space_id, Some(channel_id.as_str()));
        }
        let row = channel_row(&member, &space_id, &open).await.unwrap();
        assert_eq!(row["mode"], "read_write");
        assert_eq!(row["isPrivate"], false);
        let row = channel_row(&member, &space_id, &staff).await.unwrap();
        assert_eq!(row["mode"], "read_write");
        assert_eq!(row["isPrivate"], true);
        let row = channel_row(&member, &space_id, &news).await.unwrap();
        assert_eq!(row["mode"], "read_only");
        assert_eq!(row["isPrivate"], false);
        // A private channel the member is outside of is never listed.
        assert!(channel_row(&member, &space_id, &hidden).await.is_none());
        assert_eq!(channel_count(&member, &space_id).await, 3);
    }

    #[tokio::test]
    async fn the_access_list_follows_each_grant_and_revocation() {
        let _directory = tempfile::tempdir().unwrap();
        let owner = DesktopState::open_with_network(
            Some(_directory.path()),
            Some(crate::network::DesktopNetworkConfig::local()),
        )
        .unwrap();
        owner.create_account().await.unwrap();
        owner.start_network().await.unwrap();
        let owner_account_id = account_id_of(&owner);
        let space_id = owned_space(&owner).await;
        let channel_id = create_channel(&owner, &space_id, "staff", private_to(Vec::new())).await;

        // Only the creator's own founding grant.
        let grants = grants_of(&owner, &space_id, &channel_id).await;
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0]["grantId"].as_str().unwrap().len(), 64);
        assert_eq!(grants[0]["grantee"]["kind"], "member");
        assert_eq!(grants[0]["grantee"]["accountId"], owner_account_id.as_str());
        let membership = grants[0]["grantee"]["membershipOperationId"]
            .as_str()
            .unwrap();
        assert_eq!(membership.len(), 64);
        assert_eq!(grants[0]["mode"], "read_write");

        let role_id = define_role(&owner, &space_id, "Readers", &[]).await;
        let role = || ScopedChannelGranteeInput::Role {
            role_id: role_id.clone(),
        };
        let role_grant_id = operation_id_of(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    role(),
                    "read_only".to_owned(),
                    None,
                )
                .await
                .unwrap(),
        );
        let everyone_grant_id = operation_id_of(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    ScopedChannelGranteeInput::Everyone,
                    "read_write".to_owned(),
                    None,
                )
                .await
                .unwrap(),
        );

        let grants = grants_of(&owner, &space_id, &channel_id).await;
        assert_eq!(grants.len(), 3);
        assert!(grants.contains(&json!({
            "grantId": role_grant_id,
            "grantee": { "kind": "role", "roleId": role_id },
            "mode": "read_only",
        })));
        assert!(grants.contains(&json!({
            "grantId": everyone_grant_id,
            "grantee": { "kind": "everyone" },
            "mode": "read_write",
        })));
        // A grant to everyone opens the channel.
        let row = channel_row(&owner, &space_id, &channel_id).await.unwrap();
        assert_eq!(row["isPrivate"], false);

        // A grantee a live grant names is granted once, whatever the mode.
        assert_refused(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    role(),
                    "read_write".to_owned(),
                    None,
                )
                .await,
            ScopedErrorKind::Rejected,
        );

        let revoked = owner
            .scoped_revoke_channel_access(
                space_id.clone(),
                channel_id.clone(),
                everyone_grant_id.clone(),
            )
            .await
            .unwrap();
        assert_eq!(operation_id_of(revoked).len(), 64);
        let grants = grants_of(&owner, &space_id, &channel_id).await;
        assert_eq!(grants.len(), 2);
        assert!(
            grants
                .iter()
                .all(|grant| grant["grantId"] != everyone_grant_id.as_str())
        );
        let row = channel_row(&owner, &space_id, &channel_id).await.unwrap();
        assert_eq!(row["isPrivate"], true);

        assert_refused(
            owner
                .scoped_revoke_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    everyone_grant_id,
                )
                .await,
            ScopedErrorKind::NotFound,
        );
        assert_refused(
            owner
                .scoped_revoke_channel_access(space_id, channel_id, "5a".repeat(32))
                .await,
            ScopedErrorKind::NotFound,
        );
        owner.shutdown_network().await;
    }

    #[tokio::test]
    async fn a_member_without_manage_channels_is_refused_as_rejected() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let open = ScopedChannelAccessChoice::Open;
        let channel_id = create_channel(&owner, &space_id, "general", open).await;
        import_scope(&owner, &member, &space_id, Some(channel_id.as_str()));
        let grant_id = grants_of(&owner, &space_id, &channel_id).await[0]["grantId"]
            .as_str()
            .unwrap()
            .to_owned();

        assert_refused(
            member
                .scoped_channel_access(space_id.clone(), channel_id.clone())
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    ScopedChannelGranteeInput::Everyone,
                    "read_only".to_owned(),
                    None,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_revoke_channel_access(space_id.clone(), channel_id.clone(), grant_id)
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_refused(
            member
                .scoped_create_channel(
                    space_id.clone(),
                    "mine".to_owned(),
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_eq!(grants_of(&owner, &space_id, &channel_id).await.len(), 2);
    }

    #[tokio::test]
    async fn a_manager_outside_a_private_channel_is_refused_as_no_channel_access() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let role_id = define_role(&owner, &space_id, "Managers", &["manage_channels"]).await;
        owner
            .scoped_assign_role(space_id.clone(), role_id, member_account_id)
            .await
            .unwrap();
        import_scope(&owner, &member, &space_id, None);
        let channel_id = create_channel(&owner, &space_id, "owners", private_to(Vec::new())).await;

        assert_refused(
            member
                .scoped_channel_access(space_id.clone(), channel_id.clone())
                .await,
            ScopedErrorKind::NoChannelAccess,
        );
        assert_refused(
            member
                .scoped_grant_channel_access(
                    space_id,
                    channel_id,
                    ScopedChannelGranteeInput::Everyone,
                    "read_write".to_owned(),
                    None,
                )
                .await,
            ScopedErrorKind::NoChannelAccess,
        );
    }

    #[tokio::test]
    async fn a_grantee_that_does_not_stand_or_is_named_twice_is_refused() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let channel_id = create_channel(&owner, &space_id, "staff", private_to(Vec::new())).await;
        let unknown_role = || ScopedChannelGranteeInput::Role {
            role_id: "7c".repeat(32),
        };

        // A member grantee under an incarnation that is not its current one,
        // or naming an account that is no member.
        for stale in [
            ScopedChannelGranteeInput::Member {
                account_id: member_account_id.clone(),
                membership_operation_id: "5a".repeat(32),
            },
            ScopedChannelGranteeInput::Member {
                account_id: "6b".repeat(32),
                membership_operation_id: "5a".repeat(32),
            },
        ] {
            assert_refused(
                owner
                    .scoped_grant_channel_access(
                        space_id.clone(),
                        channel_id.clone(),
                        stale,
                        "read_write".to_owned(),
                        None,
                    )
                    .await,
                ScopedErrorKind::NotMember,
            );
        }
        assert_refused(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    unknown_role(),
                    "read_only".to_owned(),
                    None,
                )
                .await,
            ScopedErrorKind::NotFound,
        );
        assert_refused(
            owner
                .scoped_create_channel(
                    space_id.clone(),
                    "unknown role".to_owned(),
                    private_to(vec![unknown_role()]),
                    None,
                )
                .await,
            ScopedErrorKind::NotFound,
        );
        let grantee = member_grantee(&owner, &space_id, &member_account_id).await;
        let grantee_again = member_grantee(&owner, &space_id, &member_account_id).await;
        assert_refused(
            owner
                .scoped_create_channel(
                    space_id.clone(),
                    "twice".to_owned(),
                    private_to(vec![grantee, grantee_again]),
                    None,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        // The creator's own grant is always authored first.
        let creator = member_grantee(&owner, &space_id, &owner_account_id).await;
        assert_refused(
            owner
                .scoped_create_channel(
                    space_id.clone(),
                    "mine".to_owned(),
                    announcement_by(vec![creator]),
                    None,
                )
                .await,
            ScopedErrorKind::Rejected,
        );
        assert_eq!(grants_of(&owner, &space_id, &channel_id).await.len(), 1);
        assert_eq!(channel_count(&owner, &space_id).await, 1);
    }

    #[tokio::test]
    async fn a_read_only_member_is_refused_a_send() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let news = create_channel(&owner, &space_id, "news", announcement_by(Vec::new())).await;
        import_scope(&owner, &member, &space_id, Some(news.as_str()));

        assert_refused(
            member
                .scoped_send_message(space_id, news, "may I?".to_owned())
                .await,
            ScopedErrorKind::Rejected,
        );
    }

    #[tokio::test]
    async fn a_non_member_cannot_list_channel_access() {
        let (_directory, state) = ready_state().await;
        assert_refused(
            state
                .scoped_channel_access("a".repeat(64), "b".repeat(64))
                .await,
            ScopedErrorKind::NotMember,
        );
    }

    #[tokio::test]
    async fn bad_channel_access_input_is_rejected_as_invalid_input() {
        let (_directory, state) = ready_state().await;
        let space_id = owned_space(&state).await;
        let open = ScopedChannelAccessChoice::Open;
        let channel_id = create_channel(&state, &space_id, "general", open).await;
        let valid = "a".repeat(64);

        assert_refused(
            state
                .scoped_channel_access("G".repeat(64), channel_id.clone())
                .await,
            ScopedErrorKind::InvalidInput,
        );
        assert_refused(
            state
                .scoped_channel_access(space_id.clone(), "short".to_owned())
                .await,
            ScopedErrorKind::InvalidInput,
        );
        for mode in ["read", "READ_ONLY", "readOnly", ""] {
            assert_refused(
                state
                    .scoped_grant_channel_access(
                        space_id.clone(),
                        channel_id.clone(),
                        ScopedChannelGranteeInput::Everyone,
                        mode.to_owned(),
                        None,
                    )
                    .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        for history in ["retained", "ALL_RETAINED", "fromGrant", ""] {
            assert_refused(
                state
                    .scoped_grant_channel_access(
                        space_id.clone(),
                        channel_id.clone(),
                        ScopedChannelGranteeInput::Everyone,
                        "read_write".to_owned(),
                        Some(history.to_owned()),
                    )
                    .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        for grantee in [
            ScopedChannelGranteeInput::Role {
                role_id: "x".repeat(64),
            },
            ScopedChannelGranteeInput::Member {
                account_id: "A".repeat(64),
                membership_operation_id: valid.clone(),
            },
            ScopedChannelGranteeInput::Member {
                account_id: valid.clone(),
                membership_operation_id: "short".to_owned(),
            },
        ] {
            assert_refused(
                state
                    .scoped_grant_channel_access(
                        space_id.clone(),
                        channel_id.clone(),
                        grantee,
                        "read_write".to_owned(),
                        None,
                    )
                    .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        assert_refused(
            state
                .scoped_revoke_channel_access(space_id.clone(), channel_id.clone(), "B".repeat(64))
                .await,
            ScopedErrorKind::InvalidInput,
        );
        // Everyone is a private channel's or an announcement's own choice,
        // never one of its chosen grantees.
        for access in [
            private_to(vec![ScopedChannelGranteeInput::Everyone]),
            announcement_by(vec![ScopedChannelGranteeInput::Everyone]),
        ] {
            assert_refused(
                state
                    .scoped_create_channel(space_id.clone(), "bad".to_owned(), access, None)
                    .await,
                ScopedErrorKind::InvalidInput,
            );
        }
        assert_refused(
            state
                .scoped_create_channel(
                    "short".to_owned(),
                    "bad".to_owned(),
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await,
            ScopedErrorKind::InvalidInput,
        );

        // Nothing was granted or created.
        assert_eq!(grants_of(&state, &space_id, &channel_id).await.len(), 2);
        assert_eq!(channel_count(&state, &space_id).await, 1);
    }

    /// ADR 0055 plan slice S35d, owner decision 55: a grant may state its own
    /// history explicitly, overriding the Space's own policy, or leave it out
    /// to read the Space's policy instead. Either way the grant succeeds and
    /// lists like any other.
    #[tokio::test]
    async fn a_grant_may_state_its_own_history_or_take_the_space_policy() {
        let (_directory, owner) = ready_state().await;
        let space_id = owned_space(&owner).await;
        let channel_id = create_channel(&owner, &space_id, "staff", private_to(Vec::new())).await;
        let role_id = define_role(&owner, &space_id, "Readers", &[]).await;

        let explicit_grant_id = operation_id_of(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    ScopedChannelGranteeInput::Role {
                        role_id: role_id.clone(),
                    },
                    "read_only".to_owned(),
                    Some("from_grant".to_owned()),
                )
                .await
                .unwrap(),
        );
        let implicit_grant_id = operation_id_of(
            owner
                .scoped_grant_channel_access(
                    space_id.clone(),
                    channel_id.clone(),
                    ScopedChannelGranteeInput::Everyone,
                    "read_write".to_owned(),
                    None,
                )
                .await
                .unwrap(),
        );

        let grants = grants_of(&owner, &space_id, &channel_id).await;
        assert_eq!(grants.len(), 3);
        assert!(
            grants
                .iter()
                .any(|grant| grant["grantId"] == explicit_grant_id.as_str())
        );
        assert!(
            grants
                .iter()
                .any(|grant| grant["grantId"] == implicit_grant_id.as_str())
        );
    }
}
