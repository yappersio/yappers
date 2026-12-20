use super::*;
use hub_core::room_scoped_control::{
    DecodedRoomScopedControlAction, GroupChannelSeeds, RoomScopedJoinPolicy, SpaceKind,
    decode_room_scoped_control_action,
};
use hub_room::GovernanceView;

/// How long a group invite sent to a friend stays open (owner decision, 0.0.1 test #74): a
/// month, so the friend need not act at once. Space short codes keep their own lifetime.
const GROUP_FRIEND_INVITE_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Debug)]
pub struct ScopedGroupCreated {
    pub room_id: RoomId,
    pub genesis_operation_id: RoomOperationId,
    pub text_channel_id: RoomChannelId,
    pub voice_channel_id: RoomChannelId,
}

impl ScopedRoomUseCases {
    pub fn create_group(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        now_ms: u64,
    ) -> Result<ScopedGroupCreated, ScopedRoomError> {
        self.create_group_with_commit(device, name, now_ms, |room, batch, authorities| {
            self.commit_operations(
                room,
                batch,
                Vec::new(),
                authorities,
                vec![
                    StateInvalidationScope::SpaceList,
                    StateInvalidationScope::Space { room_id: room },
                ],
            )
        })
    }
    // The committer seam exercises refusal after the complete founding batch is prepared.
    pub(super) fn create_group_with_commit(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        now_ms: u64,
        commit: impl FnOnce(
            RoomId,
            Vec<SignedRoomScopedOperation>,
            &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        ) -> Result<(), ScopedRoomError>,
    ) -> Result<ScopedGroupCreated, ScopedRoomError> {
        let mut entropy = OsEntropy;
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let mut nonce = [0; 32];
        let mut text_nonce = [0; 32];
        let mut voice_nonce = [0; 32];
        entropy.fill(&mut nonce)?;
        loop {
            entropy.fill(&mut text_nonce)?;
            if text_nonce != [0; 32] {
                break;
            }
        }
        loop {
            entropy.fill(&mut voice_nonce)?;
            if voice_nonce != text_nonce && voice_nonce != [0; 32] {
                break;
            }
        }
        let genesis = RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            space_kind: SpaceKind::GROUP,
            group_channels: Some(GroupChannelSeeds {
                text_nonce,
                voice_nonce,
            }),
            creator_account_id: identity.account_id(),
            creator_device_id: device.device_id(),
            creator_device_generation: device.generation(),
            nonce,
        };
        let room_id = derive_room_scoped_room_id(&genesis)?;
        let _slot = self.app.reserve_space_action(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room_id)?;
        let result = (|| {
            let control = RoomScopedControlAction::space_created(&RoomSpaceCreatedAction {
                version: WireVersion::new(),
                kind: RoomSpaceCreatedKind::GENESIS,
                genesis,
                name: RoomName::new(name.to_owned())?,
                default_member_permissions: RoomPermissions::GROUP_MEMBER_DEFAULT,
                ext: Default::default(),
            })?;
            let signed = governance::sign(
                &self.app,
                device,
                authoring::space_scope(room_id),
                &author,
                &control,
                &[],
                now_ms,
            )?;
            let genesis_operation_id = signed.unsigned.operation_id;
            let mut batch = vec![signed];
            let mut keys = Vec::new();
            let mut ids = Vec::new();
            for (nonce, kind, label) in [
                (text_nonce, RoomChannelType::TEXT, "group-chat"),
                (voice_nonce, RoomChannelType::VOICE, "group-call"),
            ] {
                let body = RoomChannelIdBody {
                    version: WireVersion::new(),
                    room_id,
                    nonce,
                };
                let channel_id = derive_room_channel_id(&body)?;
                ids.push(channel_id);
                let scope = authoring::channel_scope(room_id, channel_id);
                let control =
                    RoomScopedControlAction::channel_created(&RoomChannelCreatedAction {
                        version: WireVersion::new(),
                        kind: RoomChannelCreatedKind::GENESIS,
                        channel_type: kind,
                        channel: body,
                        name: RoomChannelName::new(label.to_owned())?,
                        icon: None,
                        ext: Default::default(),
                    })?;
                batch.push(governance::sign(
                    &self.app, device, scope, &author, &control, &batch, now_ms,
                )?);
                for grantee in [
                    RoomChannelAccessGrantee::Member {
                        account_id: identity.account_id(),
                        membership_operation_id: genesis_operation_id,
                    },
                    RoomChannelAccessGrantee::Everyone,
                ] {
                    let control = access_granted_control(
                        grantee,
                        RoomChannelAccessMode::READ_WRITE,
                        RoomHistoryEntitlement::ALL_RETAINED,
                    )?;
                    batch.push(governance::sign(
                        &self.app, device, scope, &author, &control, &batch, now_ms,
                    )?);
                }
                let state = governance::state(&self.app, room_id)?;
                let epoch =
                    self.author_channel_epoch(device, &author, &state, channel_id, &batch, now_ms)?;
                batch.extend(epoch.operations);
                keys.push((epoch.epoch_id, epoch.epoch_key));
            }
            let mut authorities = BTreeMap::new();
            authorities.insert((room_id, identity.account_id()), Arc::clone(&author));
            commit(room_id, batch, &authorities)?;
            for (id, key) in keys {
                self.app
                    .scoped_room_runtime
                    .cache_channel_epoch_key(id, key);
            }
            self.app.scoped_room_runtime.membership_changes().publish();
            self.record_space_origin(room_id, hub_store::RoomScopedRoomOrigin::Created);
            Ok(ScopedGroupCreated {
                room_id,
                genesis_operation_id,
                text_channel_id: ids[0],
                voice_channel_id: ids[1],
            })
        })();
        if result.is_err() {
            governance::discard_authored(&self.app, room_id);
        }
        result
    }
}

/// How many other members a group's list row names and stacks before its page loads them.
pub const GROUP_PREVIEW_MEMBERS: usize = 3;

/// One of the members a group's list row shows before its page loads the member list: the first
/// others in account order, so the row stays the same until membership changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedGroupPreviewMember {
    pub account_id: AccountId,
    /// The name of the profile card this device holds of it; `None` when it holds none.
    pub display_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ScopedGroupInfo {
    pub room_id: RoomId,
    pub name: String,
    pub description: Option<String>,
    pub text_channel_id: RoomChannelId,
    pub voice_channel_id: RoomChannelId,
    pub avatar_operation_id: Option<RoomOperationId>,
    pub last_activity_ms: u64,
    pub preview_operation_id: Option<RoomOperationId>,
    pub unread_count: Option<u32>,
    pub unread_partial: bool,
    pub ongoing_call: bool,
    pub revision: u64,
    pub member_count: usize,
    /// At most [`GROUP_PREVIEW_MEMBERS`] other members, never the reader.
    pub preview_members: Vec<ScopedGroupPreviewMember>,
    pub is_owner: bool,
    pub is_admin: bool,
    pub can_invite: bool,
    pub can_edit_info: bool,
    /// Whether this account may send a camera or screen in the group's call.
    pub can_stream: bool,
    pub member_permissions: RoomPermissions,
    pub requires_approval: bool,
    pub history: RoomHistoryEntitlement,
    pub syncing: bool,
    pub archived: bool,
    /// Review of never-brick SP-3: see `ScopedSpaceSummary::keys_need_update`.
    pub keys_need_update: bool,
}
#[derive(Clone, Debug)]
pub struct ScopedGroupApprovalRequest {
    pub operation: Arc<SignedRoomScopedOperation>,
    pub issuer: AccountId,
    pub target: Option<AccountId>,
    pub created_at_ms: u64,
}
impl ScopedRoomUseCases {
    pub(super) fn require_group(
        &self,
        room: RoomId,
    ) -> Result<Arc<GovernanceState>, ScopedRoomError> {
        let state = governance::committed_state(&self.app, room)?;
        authoring::require_space_member(&state, room, self.local_account_id()?)?;
        if state.space_kind() != Some(SpaceKind::GROUP) {
            return Err(ScopedRoomError::NotGroup { room_id: room });
        }
        Ok(state)
    }
    pub fn group_info(&self, room: RoomId) -> Result<ScopedGroupInfo, ScopedRoomError> {
        let state = self.require_group(room)?;
        let local = self.local_account_id()?;
        let slots = state
            .group_channels()
            .ok_or(ScopedRoomError::Pending { missing: 1 })?;
        let channel = |nonce| {
            derive_room_channel_id(&RoomChannelIdBody {
                version: WireVersion::new(),
                room_id: room,
                nonce,
            })
        };
        let text = channel(slots.text_nonce)?;
        let voice = channel(slots.voice_nonce)?;
        let mask = state.permission_of(local).unwrap_or(RoomPermissions::NONE);
        let syncing = state.channel_type(text) != Some(RoomChannelType::TEXT)
            || state.channel_type(voice) != Some(RoomChannelType::VOICE)
            || state.channel_key_epoch(text).is_none()
            || state.channel_key_epoch(voice).is_none();
        let mut unread_count = None;
        let mut latest = None;
        if !syncing
            && !state.is_archived()
            && let Some(history) = state.channel_history(local, text)
        {
            self.settle_permissions(room, index::PermissionTarget::Channel(text))?;
            index::ensure_index_ready(&self.app, room)?;
            unread_count = Some(self.unread_badge(room, text, local, history)?);
            latest = self
                .timeline_scan(room, text, history, None, 1)?
                .0
                .last()
                .copied();
        }
        let ongoing_call = self
            .app
            .scoped_room_runtime
            .group_calls()
            .refresh(&self.app, room)
            .is_some_and(|call| !call.participants.is_empty());
        let management_ready = !state.is_archived();
        let preview: Vec<AccountId> = state
            .members_after(None)
            .map(|(account, _)| account)
            .filter(|account| *account != local)
            .take(GROUP_PREVIEW_MEMBERS)
            .collect();
        let mut names = member_profiles::member_display_names(
            &self.app,
            room,
            &state,
            local,
            preview.iter().copied(),
        );
        let preview_members = preview
            .into_iter()
            .map(|account_id| ScopedGroupPreviewMember {
                account_id,
                display_name: names.remove(&account_id).filter(|name| !name.is_empty()),
            })
            .collect();
        Ok(ScopedGroupInfo {
            preview_members,
            archived: state.is_archived(),
            keys_need_update: state.keys_held_back_for(local),
            avatar_operation_id: state.space_avatar().map(|avatar| avatar.operation_id),
            last_activity_ms: latest.map(|row| row.0).unwrap_or_else(|| {
                state
                    .membership(local)
                    .and_then(|id| state.created_at(id))
                    .unwrap_or(0)
            }),
            preview_operation_id: latest.map(|row| row.1),
            unread_count,
            unread_partial: syncing
                || unread_count
                    .is_none_or(|count| count >= projection::MAX_SCOPED_CHANNEL_UNREAD_COUNT)
                || index::others_content_waits(&self.app, room, self.local_account_id()?)?,
            ongoing_call,
            revision: self.app.store().room_scoped_revision(room)?,
            room_id: room,
            name: state
                .name()
                .map(|n| n.as_str().to_owned())
                .unwrap_or_default(),
            description: state.description().map(str::to_owned),
            text_channel_id: text,
            voice_channel_id: voice,
            member_count: state.member_count(),
            is_owner: state.owner_account_id() == Some(local),
            is_admin: state.is_admin(local),
            can_invite: management_ready && mask.contains(RoomPermissions::INVITE),
            can_edit_info: management_ready
                && (mask.contains(RoomPermissions::EDIT_INFO)
                    || mask.contains(RoomPermissions::MANAGE_SPACE)),
            can_stream: super::member_moderation::streams_now(&state, local, voice),
            member_permissions: state.everyone_permissions().standing,
            requires_approval: state.join_policy() == RoomScopedJoinPolicy::APPROVAL,
            history: state.history_policy(),
            syncing,
        })
    }
    pub fn list_groups(&self) -> Result<Vec<ScopedGroupInfo>, ScopedRoomError> {
        let mut result = Vec::new();
        for summary in self
            .list_joined_rooms()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?
        {
            let state = match governance::committed_state(&self.app, summary.room_id) {
                Ok(state) => state,
                Err(error) => {
                    tracing::warn!(room = ?summary.room_id, ?error, "skipping unreadable group");
                    continue;
                }
            };
            if state.space_kind() == Some(SpaceKind::GROUP) {
                match self.group_info(summary.room_id) {
                    Ok(info) => result.push(info),
                    Err(error) => {
                        tracing::warn!(room = ?summary.room_id, ?error, "skipping unreadable group info")
                    }
                }
            }
        }
        Ok(result)
    }
    /// Stable ID cursor; the chat adapter sorts loaded rows by entitled activity.
    pub fn list_groups_page(
        &self,
        after: Option<RoomId>,
        limit: usize,
    ) -> Result<(Vec<ScopedGroupInfo>, Option<RoomId>), ScopedRoomError> {
        let limit = limit.clamp(1, 100);
        let mut summaries = self
            .list_joined_rooms()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        summaries.sort_by_key(|summary| summary.room_id);
        let mut entries = Vec::new();
        let mut more = false;
        for summary in summaries
            .into_iter()
            .filter(|summary| after.is_none_or(|after| summary.room_id > after))
        {
            let state = match governance::committed_state(&self.app, summary.room_id) {
                Ok(state) => state,
                Err(error) => {
                    tracing::warn!(room = ?summary.room_id, ?error, "skipping unreadable group");
                    continue;
                }
            };
            if state.space_kind() != Some(SpaceKind::GROUP) {
                continue;
            }
            if entries.len() == limit {
                more = true;
                break;
            }
            match self.group_info(summary.room_id) {
                Ok(info) => entries.push(info),
                Err(error) => {
                    tracing::warn!(room = ?summary.room_id, ?error, "skipping unreadable group info")
                }
            }
        }
        let next = if more {
            entries.last().map(|entry| entry.room_id)
        } else {
            None
        };
        Ok((entries, next))
    }
    pub fn group_approval_requests(
        &self,
        room: RoomId,
        now_ms: u64,
    ) -> Result<Vec<ScopedGroupApprovalRequest>, ScopedRoomError> {
        let state = self.require_group(room)?;
        let local = self.local_account_id()?;
        if state.owner_account_id() != Some(local) && !state.is_admin(local) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::InvitePermissionDenied,
            ));
        }
        let mut requests = Vec::new();
        for (_, operation) in state.group_pending_approvals() {
            let issuer = operation.unsigned.id_body.author_account_id;
            if !state
                .permission_of(issuer)
                .is_some_and(|bits| bits.contains(RoomPermissions::INVITE))
            {
                continue;
            }
            let target = match decode_room_scoped_control_action(operation)
                .map_err(|_| ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload))?
            {
                DecodedRoomScopedControlAction::TargetInviteCreated(invite)
                    if invite.expires_at_ms > now_ms
                        && !state.is_member(invite.target_account_id)
                        && !state.is_banned(invite.target_account_id)
                        && state
                            .open_invites_to(invite.target_account_id, now_ms)
                            .next()
                            .is_none() =>
                {
                    Some(invite.target_account_id)
                }
                DecodedRoomScopedControlAction::JoinLinkCreated(link)
                    if link.expires_at_ms.is_none_or(|expiry| expiry > now_ms)
                        && !state
                            .join_links()
                            .any(|effective| effective.link_key == link.link_key) =>
                {
                    None
                }
                _ => continue,
            };
            requests.push(ScopedGroupApprovalRequest {
                operation: Arc::clone(operation),
                issuer,
                target,
                created_at_ms: operation.unsigned.id_body.created_at_ms,
            });
        }
        requests.sort_by_key(|request| {
            (
                request.created_at_ms,
                request.operation.unsigned.operation_id,
            )
        });
        requests.truncate(hub_store::MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM);
        Ok(requests)
    }
    /// Report the record's actual verdict, not today's mutable approval switch.
    pub fn group_publication_pending(
        &self,
        room: RoomId,
        id: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let state = self.require_group(room)?;
        match state.ineffective_reason(id) {
            Some(ScopedRejectReason::GroupApprovalRequired) => {
                let issuer = state
                    .group_pending_approvals()
                    .find(|(pending, _)| *pending == id)
                    .map(|(_, record)| record.unsigned.id_body.author_account_id)
                    .ok_or(ScopedRoomError::Rejected(
                        ScopedRejectReason::IneffectiveReference,
                    ))?;
                if !state
                    .permission_of(issuer)
                    .is_some_and(|mask| mask.contains(RoomPermissions::INVITE))
                {
                    return Err(ScopedRoomError::Rejected(
                        ScopedRejectReason::InviteIssuerLostRight,
                    ));
                }
                Ok(true)
            }
            Some(reason) => Err(ScopedRoomError::Rejected(reason)),
            None if state.is_effective(id) => Ok(false),
            None => Err(ScopedRoomError::Pending { missing: 1 }),
        }
    }
    pub fn request_group_invite(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        target: AccountId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        self.group_invite_with_closure(device, room, target, None, now_ms)
    }
    fn group_invite_with_closure(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        target: AccountId,
        close: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let result = (|| {
            let state = self.require_group(room)?;
            self.require_new_member_capacity(&state, target)?;
            let author = self.local_account_authority(room)?;
            super::onboarding::refuse_held(&state, author.account_id(), now_ms)?;
            let mut nonce = [0; 32];
            OsEntropy.fill(&mut nonce)?;
            let action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: target,
                invite_nonce: nonce,
                expires_at_ms: now_ms
                    .checked_add(GROUP_FRIEND_INVITE_LIFETIME_MS)
                    .ok_or(ScopedRoomError::InviteExpiryOverflow)?,
                ext: Default::default(),
            };
            let signed = governance::sign_group_request(
                &self.app,
                device,
                authoring::space_scope(room),
                &author,
                &RoomScopedControlAction::target_invite_created(&action)?,
                &[],
                now_ms,
            )?;
            let mut batch = vec![signed.clone()];
            if let Some(pending) = close {
                let cancellation = RoomScopedControlAction::target_invite_cancelled(
                    &hub_core::room_scoped_control::RoomTargetInviteCancellationAction {
                        version: WireVersion::new(),
                        invite_operation_id: pending,
                        ext: Default::default(),
                    },
                )?;
                batch.push(governance::sign(
                    &self.app,
                    device,
                    authoring::space_scope(room),
                    &author,
                    &cancellation,
                    &batch,
                    now_ms,
                )?);
            }
            let mut authorities = BTreeMap::new();
            authorities.insert((room, author.account_id()), author);
            self.commit_operations(
                room,
                batch,
                Vec::new(),
                &authorities,
                vec![StateInvalidationScope::Space { room_id: room }],
            )?;
            Ok(ScopedInviteTicket {
                room_id: room,
                invite_operation: signed,
                issuer_endpoint_hint: None,
            })
        })();
        if result.is_err() {
            governance::discard_authored(&self.app, room);
        }
        result
    }
    pub fn approve_group_invitation(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        pending: RoomOperationId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        let request = self
            .group_approval_requests(room, now_ms)?
            .into_iter()
            .find(|request| request.operation.unsigned.operation_id == pending)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::IneffectiveReference,
            ))?;
        let target = request.target.ok_or(ScopedRoomError::Rejected(
            ScopedRejectReason::InvalidPayload,
        ))?;
        self.group_invite_with_closure(device, room, target, Some(pending), now_ms)
    }
    pub fn update_group_info(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        name: Option<&str>,
        description: Option<&str>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.require_group(room)?;
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room)?;
        let control = RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: name
                    .map(|name| RoomName::new(name.to_owned()))
                    .transpose()?,
                description: description
                    .map(|description| {
                        hub_core::room_scoped_control::RoomDescription::new(description.to_owned())
                    })
                    .transpose()?,
                ext: Default::default(),
            },
        )?;
        let signed = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room),
            &author,
            &control,
            &[],
            now_ms,
        )?;
        let id = signed.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room, author.account_id()), author);
        self.commit_one(
            room,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id: room }],
        )?;
        Ok(id)
    }
}

impl ScopedRoomUseCases {
    /// Administrative approval is a fresh ordinary publication, never retroactive admission.
    pub fn approve_group_link(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        pending: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let request = self
            .group_approval_requests(room, now_ms)?
            .into_iter()
            .find(|request| request.operation.unsigned.operation_id == pending)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::IneffectiveReference,
            ))?;
        let DecodedRoomScopedControlAction::JoinLinkCreated(action) =
            decode_room_scoped_control_action(&request.operation)
                .map_err(|_| ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload))?
        else {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::InvalidPayload,
            ));
        };
        if action.expires_at_ms.is_some_and(|expiry| expiry <= now_ms) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::JoinLinkExpired,
            ));
        }
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room)?;
        let control = RoomScopedControlAction::join_link_created(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room),
            &author,
            &control,
            &[],
            now_ms,
        )?;
        let id = signed.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room, author.account_id()), author);
        self.commit_one(
            room,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id: room }],
        )?;
        Ok(id)
    }
    /// The requester keeps the seed; approval only authorizes a public link record with that key.
    pub fn group_approved_link(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        requested: RoomOperationId,
        approved: RoomOperationId,
        hint: ScopedEndpointHint,
        now_ms: u64,
    ) -> Result<crate::ScopedJoinLink, super::join_link::ScopedJoinLinkCreateError> {
        let state = self.require_group(room)?;
        let publication = state
            .join_link(approved)
            .filter(|_| state.join_link_admits(approved, now_ms))
            .ok_or(super::join_link::ScopedJoinLinkCreateError::UnknownLink {
                room_id: room,
                link_operation_id: approved,
            })?;
        let row = self.app.store().own_room_link_key(room, requested)?.ok_or(
            super::join_link::ScopedJoinLinkCreateError::UnknownLink {
                room_id: room,
                link_operation_id: requested,
            },
        )?;
        if row.owner != self.local_account_id()?
            || row.device_id != device.device_id()
            || row.device_generation != device.generation()
            || row.link_key != publication.link_key
        {
            return Err(super::join_link::ScopedJoinLinkCreateError::UnknownLink {
                room_id: room,
                link_operation_id: requested,
            });
        }
        let scope = hub_crypto::RoomJoinLinkSealScope {
            owner: row.owner,
            room_id: room,
            link_operation_id: requested,
            link_key: row.link_key,
        };
        let key = hub_crypto::open_join_link_key(
            device,
            &scope,
            &hub_crypto::RoomJoinLinkSeal {
                encapsulated_key: row.encapsulated_key,
                ciphertext: row.ciphertext,
            },
        )?;
        Ok(crate::ScopedJoinLink::new(room, approved, key, hint))
    }
}

impl ScopedRoomUseCases {
    /// Reuse ordinary cancellations/revocations to close a queued governance proposal.
    pub fn deny_group_request(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        pending: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let request = self
            .group_approval_requests(room, now_ms)?
            .into_iter()
            .find(|request| request.operation.unsigned.operation_id == pending)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::IneffectiveReference,
            ))?;
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room)?;
        let control = if request.target.is_some() {
            RoomScopedControlAction::target_invite_cancelled(
                &hub_core::room_scoped_control::RoomTargetInviteCancellationAction {
                    version: WireVersion::new(),
                    invite_operation_id: pending,
                    ext: Default::default(),
                },
            )?
        } else {
            RoomScopedControlAction::join_link_revoked(
                &hub_core::room_scoped_control::RoomJoinLinkRevokedAction {
                    version: WireVersion::new(),
                    link_operation_id: pending,
                    ext: Default::default(),
                },
            )?
        };
        let signed = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room),
            &author,
            &control,
            &[],
            now_ms,
        )?;
        let id = signed.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room, author.account_id()), author);
        self.commit_one(
            room,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id: room }],
        )?;
        Ok(id)
    }
}
