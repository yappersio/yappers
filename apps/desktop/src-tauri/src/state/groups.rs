use super::scoped_spaces::{map_scoped_room_error, parse_scoped_room_id, scoped_stale_binding};
use super::*;
use hub_app::{ScopedEndpointHint, ScopedInviteLink, ScopedInviteTicket, ScopedLinkDisplayHint};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupInfoDto {
    pub group_id: String,
    pub name: String,
    pub description: Option<String>,
    pub text_channel_id: String,
    pub voice_channel_id: String,
    pub member_count: usize,
    /// Up to three other members a list row names and stacks before the page loads the members.
    pub preview_members: Vec<GroupPreviewMemberDto>,
    pub avatar_operation_id: Option<String>,
    pub last_activity_ms: u64,
    pub preview_operation_id: Option<String>,
    pub unread_count: Option<u32>,
    pub unread_partial: bool,
    pub ongoing_call: bool,
    pub revision: u64,
    pub is_owner: bool,
    pub is_admin: bool,
    pub can_invite: bool,
    pub can_edit_info: bool,
    pub can_stream: bool,
    pub everyone_invites: bool,
    pub everyone_edits: bool,
    pub requires_approval: bool,
    pub history: String,
    pub syncing: bool,
    pub archived: bool,
    pub update_required: bool,
    /// #173: the group is locked and the Locked chats session is closed. The list hides the
    /// row; the Locked view shows it.
    pub locked: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupPreviewMemberDto {
    pub account_id: String,
    pub display_name: Option<String>,
}
impl From<hub_app::ScopedGroupInfo> for GroupInfoDto {
    fn from(info: hub_app::ScopedGroupInfo) -> Self {
        Self {
            group_id: encode_id(info.room_id.as_bytes()),
            name: info.name,
            description: info.description,
            text_channel_id: encode_id(info.text_channel_id.as_bytes()),
            voice_channel_id: encode_id(info.voice_channel_id.as_bytes()),
            avatar_operation_id: info.avatar_operation_id.map(|id| encode_id(id.as_bytes())),
            last_activity_ms: info.last_activity_ms,
            preview_operation_id: info.preview_operation_id.map(|id| encode_id(id.as_bytes())),
            unread_count: info.unread_count,
            unread_partial: info.unread_partial,
            ongoing_call: info.ongoing_call,
            revision: info.revision,
            member_count: info.member_count,
            preview_members: info
                .preview_members
                .into_iter()
                .map(|member| GroupPreviewMemberDto {
                    account_id: encode_id(member.account_id.as_bytes()),
                    display_name: member.display_name,
                })
                .collect(),
            is_owner: info.is_owner,
            is_admin: info.is_admin,
            can_invite: info.can_invite,
            can_edit_info: info.can_edit_info,
            can_stream: info.can_stream,
            everyone_invites: info
                .member_permissions
                .contains(hub_core::room_permissions::RoomPermissions::INVITE),
            everyone_edits: info
                .member_permissions
                .contains(hub_core::room_permissions::RoomPermissions::EDIT_INFO),
            requires_approval: info.requires_approval,
            history: if info.history
                == hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT
            {
                "from_join"
            } else {
                "full"
            }
            .into(),
            syncing: info.syncing,
            archived: info.archived,
            update_required: info.update_required,
            locked: false,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupInvitationDto {
    pub account_id: String,
    pub operation_id: Option<String>,
    pub pending_approval: bool,
    pub link_text: Option<String>,
    pub failed: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedGroupDto {
    pub genesis_operation_id: String,
    pub group: GroupInfoDto,
    pub invitations: Vec<GroupInvitationDto>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupCallDto {
    pub video: bool,
    pub group_id: String,
    pub voice_channel_id: String,
    pub participants: Vec<String>,
    pub ringing: bool,
    pub ring_until_ms: Option<u64>,
    pub local_joined: bool,
}

impl DesktopState {
    pub async fn scoped_list_groups(&self) -> Result<Vec<GroupInfoDto>, DesktopStateError> {
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let blocked = self.chat_lock_blocked_targets();
        Ok(self
            .app
            .scoped_rooms()
            .list_groups()
            .map_err(map_scoped_room_error)?
            .into_iter()
            .map(|info| {
                let target = hub_store::ChatLockTarget::room(info.room_id);
                let mut dto = GroupInfoDto::from(info);
                dto.locked = blocked.contains(&target);
                dto
            })
            .collect())
    }
    pub async fn scoped_group_info(
        &self,
        group_id: String,
    ) -> Result<GroupInfoDto, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let locked = self.chat_lock_blocks(hub_store::ChatLockTarget::room(room));
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let mut info: GroupInfoDto = self
            .app
            .scoped_rooms()
            .group_info(room)
            .map_err(map_scoped_room_error)?
            .into();
        info.locked = locked;
        Ok(info)
    }
    pub async fn scoped_create_group(
        &self,
        name: String,
        members: Vec<String>,
    ) -> Result<CreatedGroupDto, DesktopStateError> {
        if members.len() > 49 {
            return Err(map_scoped_room_error(hub_app::ScopedRoomError::Rejected(
                hub_app::ScopedRejectReason::SpaceFull,
            )));
        }
        let targets = members
            .iter()
            .map(|id| parse_account_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self
            .app
            .scoped_rooms()
            .create_group(device.signing_device(), &name, now);
        let created = match result {
            Ok(group) => group,
            Err(error) => {
                return Err(map_scoped_room_error(error));
            }
        };
        let local = device.identity().account_id();
        // Locks the device and releases `operations` before the invitations go out.
        drop(device);
        let mut invitations = Vec::new();
        let mut unique = std::collections::BTreeSet::new();
        for target in targets {
            if target == local || !unique.insert(target) {
                continue;
            }
            let account_id = encode_id(target.as_bytes());
            let invite = self
                .scoped_group_invite(encode_id(created.room_id.as_bytes()), account_id.clone())
                .await;
            invitations.push(invite.unwrap_or(GroupInvitationDto {
                account_id,
                operation_id: None,
                pending_approval: false,
                link_text: None,
                failed: true,
            }));
        }
        Ok(CreatedGroupDto {
            genesis_operation_id: encode_id(created.genesis_operation_id.as_bytes()),
            group: self
                .scoped_group_info(encode_id(created.room_id.as_bytes()))
                .await?,
            invitations,
        })
    }
    pub async fn scoped_update_group_info(
        &self,
        group_id: String,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<super::ScopedOperationResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().update_group_info(
            device.signing_device(),
            room,
            name.as_deref(),
            description.as_deref(),
            now,
        );
        Ok(super::ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }
    pub async fn scoped_group_call(
        &self,
        group_id: String,
    ) -> Result<GroupCallDto, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let call = self
            .app
            .scoped_rooms()
            .group_call(room)
            .map_err(map_scoped_room_error)?;
        Ok(GroupCallDto {
            video: call.video,
            group_id,
            voice_channel_id: encode_id(call.voice_channel_id.as_bytes()),
            participants: call
                .participants
                .iter()
                .map(|id| encode_id(id.as_bytes()))
                .collect(),
            ringing: call.ringing,
            ring_until_ms: call.ring_until_ms,
            local_joined: call.local_joined,
        })
    }
    pub async fn scoped_decline_group_call(
        &self,
        group_id: String,
    ) -> Result<(), DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .decline_group_call(room)
            .map_err(map_scoped_room_error)
    }
    pub async fn scoped_group_call_attention(
        &self,
        group_id: String,
        muted: bool,
        dnd: bool,
    ) -> Result<(), DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .set_group_call_attention(room, muted, dnd)
            .map_err(map_scoped_room_error)
    }
}

impl DesktopState {
    pub async fn scoped_group_members(
        &self,
        group_id: String,
        after: Option<String>,
        limit: usize,
    ) -> Result<super::ScopedSpaceMembersPageResponse, DesktopStateError> {
        self.scoped_group_info(group_id.clone()).await?;
        self.scoped_space_members_page(group_id, after, limit).await
    }
    pub async fn scoped_join_group_call(
        &self,
        group_id: String,
        video: bool,
    ) -> Result<super::ScopedVoiceStateResponse, DesktopStateError> {
        let group = self.scoped_group_info(group_id.clone()).await?;
        if group.syncing {
            return Err(map_scoped_room_error(hub_app::ScopedRoomError::Pending {
                missing: 1,
            }));
        }
        self.scoped_voice_join(group_id, group.voice_channel_id, video)
            .await
    }
    pub async fn scoped_group_action(
        &self,
        group_id: String,
        action: String,
        account_id: Option<String>,
    ) -> Result<GroupActionDto, DesktopStateError> {
        self.scoped_group_info(group_id.clone()).await?;
        let account = || {
            account_id
                .clone()
                .ok_or_else(super::scoped_spaces::scoped_invalid_input)
        };
        let result = match action.as_str() {
            "leave" => GroupActionDto::One(self.scoped_leave_space(group_id).await?),
            "kick" => GroupActionDto::One(self.scoped_kick_member(group_id, account()?).await?),
            "ban" => GroupActionDto::One(self.scoped_ban_member(group_id, account()?, None).await?),
            "appoint_admin" => {
                GroupActionDto::One(self.scoped_appoint_admin(group_id, account()?).await?)
            }
            "remove_admin" => {
                GroupActionDto::Many(self.scoped_remove_admin(group_id, account()?).await?)
            }
            // ADR 0063: an offer the heir accepts; the platform user
            // unlocks the root (groups pass no password).
            "transfer" => GroupActionDto::One(
                self.scoped_offer_ownership(group_id, account()?, None)
                    .await?,
            ),
            "delete" => GroupActionDto::One(self.scoped_delete_space(group_id).await?),
            _ => return Err(super::scoped_spaces::scoped_invalid_input()),
        };
        Ok(result)
    }
    pub async fn scoped_group_invite(
        &self,
        group_id: String,
        account_id: String,
    ) -> Result<GroupInvitationDto, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let target = parse_account_id(&account_id)?;
        let (hint, display) = self.group_invite_hints(room).await?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().request_group_invite(
            device.signing_device(),
            room,
            target,
            now,
        );
        let ticket = result.map_err(map_scoped_room_error)?;
        let id = ticket.invite_operation.unsigned.operation_id;
        let pending_approval = self
            .app
            .scoped_rooms()
            .group_publication_pending(room, id)
            .map_err(map_scoped_room_error)?;
        let link_text = (!pending_approval)
            .then(|| group_invite_text(ticket, hint, display))
            .transpose()?;
        Ok(GroupInvitationDto {
            account_id,
            operation_id: Some(encode_id(id.as_bytes())),
            pending_approval,
            link_text,
            failed: false,
        })
    }
    async fn group_invite_hints(
        &self,
        room: hub_core::ids::RoomId,
    ) -> Result<(ScopedEndpointHint, Option<ScopedLinkDisplayHint>), DesktopStateError> {
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
            self.app
                .scoped_rooms()
                .group_info(room)
                .map_err(map_scoped_room_error)?;
        }
        self.open_network_content().await;
        self.network
            .lock()
            .await
            .scoped_link_hints(Arc::clone(&self.app), room)
            .await
            .map_err(super::scoped_spaces::map_scoped_endpoint_hint_network_error)
    }
    pub async fn scoped_group_settings(
        &self,
        group_id: String,
        everyone_invites: bool,
        everyone_edits: bool,
        approval: bool,
        full_history: bool,
    ) -> Result<(), DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let rooms = self.app.scoped_rooms();
        let info = match rooms.group_info(room) {
            Ok(info) => info,
            Err(error) => {
                return Err(map_scoped_room_error(error));
            }
        };
        let mut mask = hub_core::room_permissions::RoomPermissions::GROUP_MEMBER_BASE;
        if everyone_invites {
            mask = mask.union(hub_core::room_permissions::RoomPermissions::INVITE);
        }
        if everyone_edits {
            mask = mask.union(hub_core::room_permissions::RoomPermissions::EDIT_INFO);
        }

        (|| {
            if mask != info.member_permissions {
                rooms
                    .set_everyone_permissions(device.signing_device(), room, mask, now)
                    .map_err(map_scoped_room_error)?;
            }
            if approval != info.requires_approval {
                rooms
                    .set_join_policy(
                        device.signing_device(),
                        room,
                        if approval {
                            hub_core::room_scoped_control::RoomScopedJoinPolicy::APPROVAL
                        } else {
                            hub_core::room_scoped_control::RoomScopedJoinPolicy::INVITE_ONLY
                        },
                        now,
                    )
                    .map_err(super::scoped_space_settings::map_scoped_join_request_error)?;
            }
            if full_history
                != (info.history
                    == hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED)
            {
                rooms
                    .set_history_policy(
                        device.signing_device(),
                        room,
                        if full_history {
                            hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED
                        } else {
                            hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT
                        },
                        now,
                    )
                    .map_err(map_scoped_room_error)?;
            }
            Ok::<_, DesktopStateError>(())
        })()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupApprovalDto {
    pub operation_id: String,
    pub issuer: String,
    pub target: Option<String>,
    pub requested_at_ms: u64,
    pub kind: String,
}
impl DesktopState {
    pub async fn scoped_group_approvals(
        &self,
        group_id: String,
    ) -> Result<Vec<GroupApprovalDto>, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let mut requests = self
            .app
            .scoped_rooms()
            .group_approval_requests(room, now_ms()?)
            .map_err(map_scoped_room_error)?
            .into_iter()
            .map(|request| GroupApprovalDto {
                operation_id: encode_id(request.operation.unsigned.operation_id.as_bytes()),
                issuer: encode_id(request.issuer.as_bytes()),
                target: request.target.map(|id| encode_id(id.as_bytes())),
                requested_at_ms: request.created_at_ms,
                kind: if request.target.is_some() {
                    "invite"
                } else {
                    "link"
                }
                .into(),
            })
            .collect::<Vec<_>>();
        // One product queue also projects the existing 6e signed join-request book.
        requests.extend(
            self.app
                .scoped_rooms()
                .pending_join_requests(room, now_ms()?)
                .map_err(super::scoped_space_settings::map_scoped_join_request_error)?
                .into_iter()
                .filter_map(|request| {
                    Some(GroupApprovalDto {
                        operation_id: encode_id(request.link_operation_id?.as_bytes()),
                        issuer: encode_id(request.requester_account_id.as_bytes()),
                        target: Some(encode_id(request.requester_account_id.as_bytes())),
                        requested_at_ms: request.requested_at_ms,
                        kind: "join".into(),
                    })
                }),
        );
        requests.sort_by_key(|request| (request.requested_at_ms, request.operation_id.clone()));
        requests.truncate(256);
        Ok(requests)
    }

    pub async fn scoped_approve_group_request(
        &self,
        group_id: String,
        operation_id: String,
        kind: String,
    ) -> Result<GroupApprovalResultDto, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let operation = super::scoped_spaces::parse_scoped_operation_id(&operation_id)?;
        let hints = if kind == "invite" {
            Some(self.group_invite_hints(room).await?)
        } else {
            None
        };
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = match kind.as_str() {
            "invite" => self
                .app
                .scoped_rooms()
                .approve_group_invitation(device.signing_device(), room, operation, now)
                .map(|ticket| (ticket.invite_operation.unsigned.operation_id, Some(ticket))),
            "link" => self
                .app
                .scoped_rooms()
                .approve_group_link(device.signing_device(), room, operation, now)
                .map(|id| (id, None)),
            _ => {
                return Err(super::scoped_spaces::scoped_invalid_input());
            }
        };
        let (id, ticket) = result.map_err(map_scoped_room_error)?;
        let link_text = match (ticket, hints) {
            (Some(ticket), Some((hint, display))) => {
                Some(group_invite_text(ticket, hint, display)?)
            }
            _ => None,
        };
        Ok(GroupApprovalResultDto {
            operation_id: encode_id(id.as_bytes()),
            link_text,
        })
    }
    pub async fn scoped_create_group_link(
        &self,
        group_id: String,
        expires_in_ms: Option<u64>,
        max_uses: Option<u16>,
        requires_approval: bool,
    ) -> Result<GroupLinkCreatedDto, DesktopStateError> {
        self.scoped_group_info(group_id.clone()).await?;
        let room = parse_scoped_room_id(&group_id)?;
        let link = self
            .scoped_create_join_link(group_id, expires_in_ms, max_uses, requires_approval)
            .await?;
        let operation = super::scoped_spaces::parse_scoped_operation_id(&link.link_operation_id)?;
        let pending_approval = self
            .app
            .scoped_rooms()
            .group_publication_pending(room, operation)
            .map_err(map_scoped_room_error)?;
        Ok(GroupLinkCreatedDto {
            link_operation_id: link.link_operation_id,
            link_text: (!pending_approval).then_some(link.link_text),
            pending_approval,
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "result", rename_all = "snake_case")]
pub enum GroupActionDto {
    One(super::ScopedOperationResponse),
    Many(super::ScopedOperationsResponse),
}
impl DesktopState {
    pub async fn scoped_deny_group_request(
        &self,
        group_id: String,
        operation_id: String,
    ) -> Result<super::ScopedOperationResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let operation = super::scoped_spaces::parse_scoped_operation_id(&operation_id)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().deny_group_request(
            device.signing_device(),
            room,
            operation,
            now,
        );
        Ok(super::ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }
    pub async fn scoped_group_approved_link_text(
        &self,
        group_id: String,
        requested: String,
        approved: String,
    ) -> Result<super::ScopedJoinLinkResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&group_id)?;
        let requested = super::scoped_spaces::parse_scoped_operation_id(&requested)?;
        let approved = super::scoped_spaces::parse_scoped_operation_id(&approved)?;
        self.with_link_hints(room, |rooms, device, hint, now| {
            rooms.group_approved_link(device, room, requested, approved, hint, now)
        })
        .await
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupListPageDto {
    pub groups: Vec<GroupInfoDto>,
    pub next: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupLinkCreatedDto {
    pub link_operation_id: String,
    pub link_text: Option<String>,
    pub pending_approval: bool,
}
impl DesktopState {
    pub async fn scoped_groups_page(
        &self,
        after: Option<String>,
        limit: usize,
    ) -> Result<GroupListPageDto, DesktopStateError> {
        let after = after.as_deref().map(parse_scoped_room_id).transpose()?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let (groups, next) = self
            .app
            .scoped_rooms()
            .list_groups_page(after, limit)
            .map_err(map_scoped_room_error)?;
        let blocked = self.chat_lock_blocked_targets();
        Ok(GroupListPageDto {
            groups: groups
                .into_iter()
                .map(|info| {
                    let target = hub_store::ChatLockTarget::room(info.room_id);
                    let mut dto = GroupInfoDto::from(info);
                    dto.locked = blocked.contains(&target);
                    dto
                })
                .collect(),
            next: next.map(|id| encode_id(id.as_bytes())),
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupApprovalResultDto {
    pub operation_id: String,
    pub link_text: Option<String>,
}
fn group_invite_text(
    ticket: ScopedInviteTicket,
    hint: ScopedEndpointHint,
    display: Option<ScopedLinkDisplayHint>,
) -> Result<String, DesktopStateError> {
    ScopedInviteLink::from_ticket(ScopedInviteTicket {
        issuer_endpoint_hint: Some(hint),
        ..ticket
    })
    .and_then(|link| link.with_display_hint(display))
    .and_then(ScopedInviteLink::into_text)
    .map_err(super::scoped_spaces::map_scoped_invite_link_error)
}

#[cfg(test)]
mod group_command_tests {
    use super::*;

    #[tokio::test]
    async fn group_command_settings_only_write_changed_fields() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(crate::network::DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        state.start_network().await.unwrap();
        let created = state
            .scoped_create_group("Friends".into(), vec![])
            .await
            .unwrap();
        let group = created.group.group_id;
        let before = state
            .scoped_group_info(group.clone())
            .await
            .unwrap()
            .revision;
        state
            .scoped_group_settings(group.clone(), true, false, false, true)
            .await
            .unwrap();
        assert_eq!(
            state
                .scoped_group_info(group.clone())
                .await
                .unwrap()
                .revision,
            before
        );
        state
            .scoped_group_settings(group.clone(), true, false, true, true)
            .await
            .unwrap();
        let info = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match state.scoped_group_info(group.clone()).await {
                    Err(DesktopStateError::Scoped(
                        super::super::scoped_spaces::ScopedErrorKind::Busy,
                    )) => {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    result => break result.unwrap(),
                }
            }
        })
        .await
        .unwrap();
        assert!(info.requires_approval);
        assert_eq!(info.revision, before + 1);
        state
            .scoped_group_settings(group.clone(), true, false, true, true)
            .await
            .unwrap();
        assert_eq!(
            state.scoped_group_info(group).await.unwrap().revision,
            info.revision
        );
        state.shutdown_network().await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn group_command_create_and_direct_invite_return_dialable_text() {
        use crate::network::DesktopNetworkConfig;

        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        let created = state
            .scoped_create_group("Friends".into(), vec!["2".repeat(64)])
            .await
            .unwrap();
        let invite = &created.invitations[0];
        assert!(!invite.failed && !invite.pending_approval);
        let link = ScopedInviteLink::parse(invite.link_text.as_deref().unwrap()).unwrap();
        assert_eq!(encode_id(link.room_id().as_bytes()), created.group.group_id);
        assert_eq!(
            encode_id(
                link.into_ticket()
                    .invite_operation
                    .unsigned
                    .operation_id
                    .as_bytes()
            ),
            *invite.operation_id.as_ref().unwrap()
        );
        let direct = state
            .scoped_group_invite(created.group.group_id.clone(), "3".repeat(64))
            .await
            .unwrap();
        let link = ScopedInviteLink::parse(direct.link_text.as_deref().unwrap()).unwrap();
        assert!(
            !link
                .issuer_endpoint_hint()
                .direct_addresses()
                .as_slice()
                .is_empty()
        );
        assert_eq!(encode_id(link.room_id().as_bytes()), created.group.group_id);
        let _ = state.shutdown_network().await;
    }
}
