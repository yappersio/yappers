use super::*;

extensions! {
    /// A governance action's extension region (P-SPACE-AUTHZ sections 1 and
    /// 6). It ends the governance record, so it is the record's own.
    pub struct RoomScopedControlExtensions {
        /// Ignorable: the Space-scope heads a channel-scope record was
        /// written under.
        2 => anchor: RoomScopedAnchor,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedControlAction {
    pub version: WireVersion,
    pub kind: RoomScopedControlKind,
    pub body: BoundedBytes<ROOM_SCOPED_CONTROL_BODY_BYTES>,
    pub ext: RoomScopedControlExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedRoomScopedControlAction {
    Denial(RoomScopedDenialAction),
    ObservedUnban(RoomObservedUnbanAction),
    ChannelAccessGranted(RoomChannelAccessGrantedAction),
    TargetInviteCreated(RoomTargetInviteAction),
    TargetInviteAccepted(RoomTargetInviteAcceptanceAction),
    TargetInviteCancelled(RoomTargetInviteCancellationAction),
    SpaceCreated(RoomSpaceCreatedAction),
    ChannelCreated(RoomChannelCreatedAction),
    ChannelAppSet(RoomChannelAppSetAction),
    ChannelKeyEpoch(Box<ChannelKeyEpochAnnouncementAction>),
    CategoryCreated(RoomCategoryCreatedAction),
    CategoryUpdated(RoomCategoryUpdatedAction),
    CategoryArchived(RoomCategoryArchivedAction),
    ChannelPlacementSet(RoomChannelPlacementSetAction),
    SpaceAvatarSet(RoomSpaceAvatarSetAction),
    SpaceJoinPolicySet(RoomSpaceJoinPolicySetAction),
    SpaceInfrastructureSet(RoomSpaceInfrastructureSetAction),
    RoleDefined(RoomRoleDefinedAction),
    RoleUpdated(RoomRoleUpdatedAction),
    RoleDeleted(RoomRoleDeletedAction),
    RoleAssigned(RoomRoleAssignedAction),
    RoleUnassigned(RoomRoleUnassignedAction),
    AdminAppointed(RoomAdminAppointedAction),
    AdminRemoved(RoomAdminRemovedAction),
    ChannelAccessRevoked(RoomChannelAccessRevokedAction),
    SpaceHistoryPolicySet(RoomSpaceHistoryPolicySetAction),
    ChannelUpdated(RoomChannelUpdatedAction),
    ChannelArchived(RoomChannelArchivedAction),
    SpaceUpdated(RoomSpaceUpdatedAction),
    SpaceArchived(RoomSpaceArchivedAction),
    MessagePinned(RoomMessagePinnedAction),
    MessageUnpinned(RoomMessageUnpinnedAction),
    LossVoided(RoomLossVoidedAction),
    OwnershipOffered(RoomOwnershipOfferedAction),
    OwnershipAccepted(RoomOwnershipAcceptedAction),
    OwnershipOfferClosed(RoomOwnershipOfferClosedAction),
    WordFilterSet(RoomWordFilterSetAction),
    WordFilterEntriesSet(RoomWordFilterEntriesSetAction),
    AutoModSet(RoomAutoModSetAction),
    AutoModLinkDomainsSet(RoomAutoModLinkDomainsSetAction),
    MessageApproved(RoomMessageApprovedAction),
    GovernanceCheckpoint(RoomGovernanceCheckpointAction),
    SpaceEveryonePermissionsSet(RoomSpaceEveryonePermissionsSetAction),
    ChannelPermissionOverrideSet(RoomChannelPermissionOverrideSetAction),
    CategoryPermissionOverrideSet(RoomCategoryPermissionOverrideSetAction),
    ChannelPermissionSyncSet(RoomChannelPermissionSyncSetAction),
    MemberPurged(RoomMemberPurgedAction),
    DevicePastFixed(RoomDevicePastFixedAction),
    ContentPruned(RoomContentPrunedAction),
    ChannelSlowModeSet(RoomChannelSlowModeSetAction),
    NewMemberWaitSet(RoomNewMemberWaitSetAction),
    MemberTimedOut(RoomMemberTimedOutAction),
    SpaceJoinGuardSet(RoomSpaceJoinGuardSetAction),
    JoinLinkCreated(RoomJoinLinkCreatedAction),
    JoinLinkRevoked(RoomJoinLinkRevokedAction),
    SpaceSoundAdded(RoomSpaceSoundAddedAction),
    SpaceSoundUpdated(RoomSpaceSoundUpdatedAction),
    SpaceSoundRemoved(RoomSpaceSoundRemovedAction),
    SpacePersonalSoundsSet(SpacePersonalSoundsSet),
    ThreadCreated(RoomThreadCreatedAction),
    ThreadUpdated(RoomThreadUpdatedAction),
    ForumTagsSet(RoomForumTagsSetAction),
    OnboardingSet(Box<RoomOnboardingSetAction>),
    OnboardingAccepted(RoomOnboardingAcceptedAction),
    CreationBucketOpened(RoomCreationBucketOpenedAction),
    /// A record this build cannot apply (P-FORWARD-COMPAT slice 4): only
    /// [`decode_room_scoped_control_action`] reports it, through
    /// [`crate::room_scoped_governance::GovernanceRecord::decode_action`],
    /// so a record that rests on it is judged as usual. Never authored.
    Unknown(RoomScopedUnknownAction),
}

/// What [`DecodedRoomScopedControlAction::Unknown`] knows of a record: its
/// action's kind code and the part this build does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedUnknownAction {
    pub kind: RoomScopedControlKind,
    pub part: UnknownGovernancePart,
}

impl RoomScopedUnknownAction {
    /// A record of `kind` that does not say what that kind means: it is kept
    /// as a build without the kind keeps it.
    #[must_use]
    pub const fn of_kind(kind: RoomScopedControlKind) -> Self {
        Self {
            kind,
            part: UnknownGovernancePart::Action(UnknownPart::Kind(kind.code())),
        }
    }

    /// Whether a build holding the record stops managing the Space (see
    /// [`UnknownGovernancePart::is_critical`]).
    #[must_use]
    pub const fn is_critical(self) -> bool {
        self.part.is_critical()
    }
}

impl RoomChannelAccessGrantedAction {
    /// The grantee's identifiers are nonzero, and this build knows the
    /// history entitlement and the mode.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.history.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(
                self.history.code(),
            ));
        }
        self.mode.known()?;
        self.grantee.validate_shape()
    }
}

impl RoomChannelAccessRevokedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.grant_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

impl RoomScopedDenialAction {
    /// A kick or a leave names a nonzero membership incarnation, a ban none.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        match (self.kind, self.grant_operation_id) {
            (RoomScopedDenialKind::GRANT_REVOKED | RoomScopedDenialKind::MEMBER_LEFT, Some(id))
                if id.as_bytes() != &[0; 32] => {}
            (RoomScopedDenialKind::ACCOUNT_BANNED, None) => {}
            _ => return Err(RoomScopedControlShapeError::InvalidGrant),
        }
        Ok(())
    }
}

impl RoomObservedUnbanAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.observed_ban_ids.is_empty()
            || self
                .observed_ban_ids
                .as_slice()
                .iter()
                .any(|id| id.as_bytes() == &[0; 32])
            || self
                .observed_ban_ids
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(RoomScopedControlShapeError::InvalidObservedBans);
        }
        Ok(())
    }
}

impl RoomScopedControlAction {
    pub fn space_everyone_permissions_set(
        body: &RoomSpaceEveryonePermissionsSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_EVERYONE_PERMISSIONS_SET, body)
    }
    pub fn channel_permission_override_set(
        body: &RoomChannelPermissionOverrideSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_PERMISSION_OVERRIDE_SET, body)
    }
    pub fn category_permission_override_set(
        body: &RoomCategoryPermissionOverrideSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(
            RoomScopedControlKind::CATEGORY_PERMISSION_OVERRIDE_SET,
            body,
        )
    }
    pub fn channel_permission_sync_set(
        body: &RoomChannelPermissionSyncSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_PERMISSION_SYNC_SET, body)
    }
    pub fn device_past_fixed(body: &RoomDevicePastFixedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::DEVICE_PAST_FIXED, body)
    }
    pub fn member_purged(body: &RoomMemberPurgedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::MEMBER_PURGED, body)
    }
    pub fn content_pruned(body: &RoomContentPrunedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CONTENT_PRUNED, body)
    }
    pub fn channel_slow_mode_set(
        body: &RoomChannelSlowModeSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_SLOW_MODE_SET, body)
    }
    pub fn new_member_wait_set(
        body: &RoomNewMemberWaitSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::NEW_MEMBER_WAIT_SET, body)
    }
    pub fn member_timed_out(body: &RoomMemberTimedOutAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::MEMBER_TIMED_OUT, body)
    }
    pub fn space_join_guard_set(
        body: &RoomSpaceJoinGuardSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_JOIN_GUARD_SET, body)
    }
    pub fn join_link_created(body: &RoomJoinLinkCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::JOIN_LINK_CREATED, body)
    }
    pub fn join_link_revoked(body: &RoomJoinLinkRevokedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::JOIN_LINK_REVOKED, body)
    }
    pub fn target_invite_accepted(
        body: &RoomTargetInviteAcceptanceAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::TARGET_INVITE_ACCEPTED, body)
    }
    pub fn target_invite_cancelled(
        body: &RoomTargetInviteCancellationAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::TARGET_INVITE_CANCELLED, body)
    }
    pub fn target_invite_created(
        body: &RoomTargetInviteAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::TARGET_INVITE_CREATED, body)
    }
    pub fn channel_access_granted(
        body: &RoomChannelAccessGrantedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_ACCESS_GRANTED, body)
    }
    pub fn denial(body: &RoomScopedDenialAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::DENIAL, body)
    }
    pub fn observed_unban(body: &RoomObservedUnbanAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OBSERVED_UNBAN, body)
    }
    pub fn space_created(body: &RoomSpaceCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_CREATED, body)
    }
    pub fn channel_created(body: &RoomChannelCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_CREATED, body)
    }
    pub fn channel_app_set(body: &RoomChannelAppSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_APP_SET, body)
    }
    pub fn channel_key_epoch(
        body: &ChannelKeyEpochAnnouncementAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_KEY_EPOCH, body)
    }
    pub fn category_created(body: &RoomCategoryCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CATEGORY_CREATED, body)
    }
    pub fn category_updated(body: &RoomCategoryUpdatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CATEGORY_UPDATED, body)
    }
    pub fn category_archived(
        body: &RoomCategoryArchivedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CATEGORY_ARCHIVED, body)
    }
    pub fn channel_placement_set(
        body: &RoomChannelPlacementSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_PLACEMENT_SET, body)
    }
    pub fn space_avatar_set(body: &RoomSpaceAvatarSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_AVATAR_SET, body)
    }
    pub fn space_join_policy_set(
        body: &RoomSpaceJoinPolicySetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_JOIN_POLICY_SET, body)
    }
    pub fn space_infrastructure_set(
        body: &RoomSpaceInfrastructureSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_INFRASTRUCTURE_SET, body)
    }
    pub fn space_sound_added(body: &RoomSpaceSoundAddedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_SOUND_ADDED, body)
    }
    pub fn space_sound_updated(
        body: &RoomSpaceSoundUpdatedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_SOUND_UPDATED, body)
    }
    pub fn thread_created(body: &RoomThreadCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::THREAD_CREATED, body)
    }
    pub fn thread_updated(body: &RoomThreadUpdatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::THREAD_UPDATED, body)
    }
    pub fn forum_tags_set(body: &RoomForumTagsSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::FORUM_TAGS_SET, body)
    }
    pub fn onboarding_set(body: &RoomOnboardingSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ONBOARDING_SET, body)
    }
    pub fn onboarding_accepted(
        body: &RoomOnboardingAcceptedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ONBOARDING_ACCEPTED, body)
    }
    pub fn space_sound_removed(
        body: &RoomSpaceSoundRemovedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_SOUND_REMOVED, body)
    }
    pub fn space_personal_sounds_set(
        body: &SpacePersonalSoundsSet,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET, body)
    }
    pub fn role_defined(body: &RoomRoleDefinedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ROLE_DEFINED, body)
    }
    pub fn role_updated(body: &RoomRoleUpdatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ROLE_UPDATED, body)
    }
    pub fn role_deleted(body: &RoomRoleDeletedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ROLE_DELETED, body)
    }
    pub fn role_assigned(body: &RoomRoleAssignedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ROLE_ASSIGNED, body)
    }
    pub fn role_unassigned(body: &RoomRoleUnassignedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ROLE_UNASSIGNED, body)
    }
    pub fn admin_appointed(body: &RoomAdminAppointedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ADMIN_APPOINTED, body)
    }
    pub fn admin_removed(body: &RoomAdminRemovedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::ADMIN_REMOVED, body)
    }
    pub fn channel_access_revoked(
        body: &RoomChannelAccessRevokedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_ACCESS_REVOKED, body)
    }
    pub fn space_history_policy_set(
        body: &RoomSpaceHistoryPolicySetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_HISTORY_POLICY_SET, body)
    }
    pub fn channel_updated(body: &RoomChannelUpdatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_UPDATED, body)
    }
    pub fn channel_archived(body: &RoomChannelArchivedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_ARCHIVED, body)
    }
    pub fn space_updated(body: &RoomSpaceUpdatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_UPDATED, body)
    }
    pub fn space_archived(body: &RoomSpaceArchivedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_ARCHIVED, body)
    }
    pub fn message_pinned(body: &RoomMessagePinnedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::MESSAGE_PINNED, body)
    }
    pub fn message_unpinned(body: &RoomMessageUnpinnedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::MESSAGE_UNPINNED, body)
    }
    pub fn creation_bucket_opened(
        body: &RoomCreationBucketOpenedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CREATION_BUCKET_OPENED, body)
    }
    pub fn loss_voided(body: &RoomLossVoidedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::LOSS_VOIDED, body)
    }
    pub fn ownership_offered(
        body: &RoomOwnershipOfferedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OWNERSHIP_OFFERED, body)
    }
    pub fn ownership_accepted(
        body: &RoomOwnershipAcceptedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OWNERSHIP_ACCEPTED, body)
    }
    pub fn ownership_offer_closed(
        body: &RoomOwnershipOfferClosedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OWNERSHIP_OFFER_CLOSED, body)
    }
    pub fn word_filter_set(body: &RoomWordFilterSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::WORD_FILTER_SET, body)
    }
    pub fn word_filter_entries_set(
        body: &RoomWordFilterEntriesSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::WORD_FILTER_ENTRIES_SET, body)
    }
    pub fn automod_set(body: &RoomAutoModSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::AUTOMOD_SET, body)
    }
    pub fn automod_link_domains_set(
        body: &RoomAutoModLinkDomainsSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::AUTOMOD_LINK_DOMAINS_SET, body)
    }
    pub fn message_approved(body: &RoomMessageApprovedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::MESSAGE_APPROVED, body)
    }
    pub fn governance_checkpoint(
        body: &RoomGovernanceCheckpointAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::GOVERNANCE_CHECKPOINT, body)
    }

    fn encode<T: CanonicalBody>(
        kind: RoomScopedControlKind,
        body: &T,
    ) -> Result<Self, CanonicalWireError> {
        let bytes = encode_canonical_body(body)?;
        let len = bytes.len();
        Ok(Self {
            version: WireVersion::new(),
            kind,
            body: BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "room-scoped-control-body-v1",
                actual: len,
                max: ROOM_SCOPED_CONTROL_BODY_BYTES,
            })?,
            ext: RoomScopedControlExtensions::default(),
        })
    }

    /// This record as written under `anchor` (P-SPACE-AUTHZ section 1).
    #[must_use]
    pub fn anchored(mut self, anchor: RoomScopedAnchor) -> Self {
        self.ext.anchor = Some(anchor);
        self
    }

    /// The anchor the record was written under, if it names one.
    #[must_use]
    pub fn anchor(&self) -> Option<&RoomScopedAnchor> {
        self.ext.anchor.as_ref()
    }

    pub fn decode(&self) -> Result<DecodedRoomScopedControlAction, CanonicalWireError> {
        match self.kind {
            RoomScopedControlKind::DENIAL => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::Denial),
            RoomScopedControlKind::OBSERVED_UNBAN => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ObservedUnban),
            RoomScopedControlKind::CHANNEL_ACCESS_GRANTED => {
                RoomChannelAccessGrantedAction::decode(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelAccessGranted)
            }
            RoomScopedControlKind::TARGET_INVITE_CREATED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::TargetInviteCreated)
            }
            RoomScopedControlKind::TARGET_INVITE_ACCEPTED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::TargetInviteAccepted)
            }
            RoomScopedControlKind::TARGET_INVITE_CANCELLED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::TargetInviteCancelled)
            }
            RoomScopedControlKind::SPACE_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::SpaceCreated),
            RoomScopedControlKind::CHANNEL_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ChannelCreated),
            RoomScopedControlKind::CHANNEL_APP_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ChannelAppSet),
            RoomScopedControlKind::CHANNEL_KEY_EPOCH => decode_canonical_body(self.body.as_slice())
                .map(Box::new)
                .map(DecodedRoomScopedControlAction::ChannelKeyEpoch),
            RoomScopedControlKind::CATEGORY_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::CategoryCreated),
            RoomScopedControlKind::CATEGORY_UPDATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::CategoryUpdated),
            RoomScopedControlKind::CATEGORY_ARCHIVED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::CategoryArchived),
            RoomScopedControlKind::CHANNEL_PLACEMENT_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelPlacementSet)
            }
            RoomScopedControlKind::SPACE_AVATAR_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::SpaceAvatarSet),
            RoomScopedControlKind::SPACE_JOIN_POLICY_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceJoinPolicySet)
            }
            RoomScopedControlKind::SPACE_INFRASTRUCTURE_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceInfrastructureSet)
            }
            RoomScopedControlKind::ROLE_DEFINED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RoleDefined),
            RoomScopedControlKind::ROLE_UPDATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RoleUpdated),
            RoomScopedControlKind::ROLE_DELETED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RoleDeleted),
            RoomScopedControlKind::ROLE_ASSIGNED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RoleAssigned),
            RoomScopedControlKind::ROLE_UNASSIGNED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RoleUnassigned),
            RoomScopedControlKind::ADMIN_APPOINTED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::AdminAppointed),
            RoomScopedControlKind::ADMIN_REMOVED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::AdminRemoved),
            RoomScopedControlKind::CHANNEL_ACCESS_REVOKED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelAccessRevoked)
            }
            RoomScopedControlKind::SPACE_HISTORY_POLICY_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceHistoryPolicySet)
            }
            RoomScopedControlKind::CHANNEL_UPDATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ChannelUpdated),
            RoomScopedControlKind::CHANNEL_ARCHIVED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ChannelArchived),
            RoomScopedControlKind::SPACE_UPDATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::SpaceUpdated),
            RoomScopedControlKind::SPACE_ARCHIVED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::SpaceArchived),
            RoomScopedControlKind::MESSAGE_PINNED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MessagePinned),
            RoomScopedControlKind::MESSAGE_UNPINNED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MessageUnpinned),
            RoomScopedControlKind::LOSS_VOIDED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::LossVoided),
            RoomScopedControlKind::OWNERSHIP_OFFERED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::OwnershipOffered),
            RoomScopedControlKind::OWNERSHIP_ACCEPTED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::OwnershipAccepted)
            }
            RoomScopedControlKind::OWNERSHIP_OFFER_CLOSED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::OwnershipOfferClosed)
            }
            RoomScopedControlKind::WORD_FILTER_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::WordFilterSet),
            RoomScopedControlKind::WORD_FILTER_ENTRIES_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::WordFilterEntriesSet)
            }
            RoomScopedControlKind::AUTOMOD_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::AutoModSet),
            RoomScopedControlKind::AUTOMOD_LINK_DOMAINS_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::AutoModLinkDomainsSet)
            }
            RoomScopedControlKind::MESSAGE_APPROVED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MessageApproved),
            RoomScopedControlKind::GOVERNANCE_CHECKPOINT => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::GovernanceCheckpoint)
            }
            RoomScopedControlKind::SPACE_EVERYONE_PERMISSIONS_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet)
            }
            RoomScopedControlKind::CHANNEL_PERMISSION_OVERRIDE_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelPermissionOverrideSet)
            }
            RoomScopedControlKind::CATEGORY_PERMISSION_OVERRIDE_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::CategoryPermissionOverrideSet)
            }
            RoomScopedControlKind::CHANNEL_PERMISSION_SYNC_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelPermissionSyncSet)
            }
            RoomScopedControlKind::MEMBER_PURGED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MemberPurged),
            RoomScopedControlKind::DEVICE_PAST_FIXED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::DevicePastFixed),
            RoomScopedControlKind::CONTENT_PRUNED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ContentPruned),
            RoomScopedControlKind::CHANNEL_SLOW_MODE_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelSlowModeSet)
            }
            RoomScopedControlKind::NEW_MEMBER_WAIT_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::NewMemberWaitSet)
            }
            RoomScopedControlKind::MEMBER_TIMED_OUT => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MemberTimedOut),
            RoomScopedControlKind::SPACE_JOIN_GUARD_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceJoinGuardSet)
            }
            RoomScopedControlKind::JOIN_LINK_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::JoinLinkCreated),
            RoomScopedControlKind::JOIN_LINK_REVOKED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::JoinLinkRevoked),
            RoomScopedControlKind::SPACE_SOUND_ADDED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::SpaceSoundAdded),
            RoomScopedControlKind::SPACE_SOUND_UPDATED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceSoundUpdated)
            }
            RoomScopedControlKind::THREAD_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ThreadCreated),
            RoomScopedControlKind::THREAD_UPDATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ThreadUpdated),
            RoomScopedControlKind::FORUM_TAGS_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ForumTagsSet),
            RoomScopedControlKind::SPACE_SOUND_REMOVED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceSoundRemoved)
            }
            // 0.0.2 does not know this kind: it stores one whatever its body
            // says, and what its devices sign next rests on it. A body this
            // build cannot read is therefore unknown, never malformed, so
            // those records do not wait here for good.
            RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET => {
                match decode_canonical_body(self.body.as_slice()) {
                    Ok(set) => Ok(DecodedRoomScopedControlAction::SpacePersonalSoundsSet(set)),
                    Err(unknown @ CanonicalWireError::Unknown(_)) => Err(unknown),
                    Err(_) => Err(CanonicalWireError::Unknown(UnknownPart::Kind(
                        self.kind.code(),
                    ))),
                }
            }
            RoomScopedControlKind::ONBOARDING_SET => decode_canonical_body(self.body.as_slice())
                .map(Box::new)
                .map(DecodedRoomScopedControlAction::OnboardingSet),
            RoomScopedControlKind::ONBOARDING_ACCEPTED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::OnboardingAccepted)
            }
            RoomScopedControlKind::CREATION_BUCKET_OPENED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::CreationBucketOpened)
            }
            kind => Err(CanonicalWireError::Unknown(UnknownPart::Kind(kind.code()))),
        }
    }
}

/// Does not verify the device signature, issuer permission, referenced grant,
/// observed-ban causality, current effective
/// denial, subject membership, referenced role, assignment or appointment,
/// permission-source dependencies, or history eligibility.
pub fn decode_room_scoped_control_action(
    operation: &SignedRoomScopedOperation,
) -> Result<DecodedRoomScopedControlAction, RoomScopedControlDecodeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedControlDecodeError::InvalidEnvelope)?;
    let operation = &operation.unsigned.id_body;
    if operation.operation_kind != RoomOperationKind::GOVERNANCE {
        return Err(RoomScopedControlDecodeError::InvalidEnvelope);
    }
    // ADR 0055 plan slice S46m: the body is a governance record, its
    // required header before the action.
    let record = crate::room_scoped_governance::decode_governance_record_body(
        operation.operation_body.as_slice(),
    )?;
    let public = operation.scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
    let channel_scope = operation.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY;
    let channel = channel_scope && operation.authority.channel_scope.is_some();
    let decoded = match record.decode_action()? {
        // As a body it cannot read (see `RoomScopedControlAction::decode`):
        // 0.0.2 stores this kind in a channel's scope too, where it sets
        // nothing.
        DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_) if channel_scope => {
            DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction::of_kind(
                record.action.kind,
            ))
        }
        decoded => decoded,
    };
    let allowed = match &decoded {
        // A denial ends a Space membership and lives in the Space scope only
        // (ADR 0055 owner decision 28). A channel's own access ends through
        // CHANNEL_ACCESS_REVOKED (plan slice S34c).
        DecodedRoomScopedControlAction::Denial(_) => public,
        DecodedRoomScopedControlAction::ObservedUnban(_) => public,
        // ADR 0055 plan slice S34c, owner decision 32: a channel's access
        // list, its grants and their revocations, lives in the channel's own
        // scope; the Space scope never names a channel.
        DecodedRoomScopedControlAction::ChannelAccessGranted(_)
        | DecodedRoomScopedControlAction::ChannelAccessRevoked(_) => channel,
        DecodedRoomScopedControlAction::TargetInviteCreated(_) => public,
        DecodedRoomScopedControlAction::TargetInviteAccepted(_)
        | DecodedRoomScopedControlAction::TargetInviteCancelled(_) => public,
        DecodedRoomScopedControlAction::SpaceCreated(_) => public,
        // The first operation of a channel scope carries no channel scope yet.
        DecodedRoomScopedControlAction::ChannelCreated(_) => {
            channel_scope && operation.authority.channel_scope.is_none()
        }
        // Plan slice S1: an app room's pin is part of that channel's own
        // authority, beside its name and settings.
        DecodedRoomScopedControlAction::ChannelAppSet(_) => channel,
        // P-KEY-BUNDLE section 1: an epoch of one channel's line lives in
        // that channel's scope; one of the Space's line, which keys every
        // everyone-readable channel, in the Space scope.
        DecodedRoomScopedControlAction::ChannelKeyEpoch(announcement) => {
            channel
                || (public
                    && announcement.epoch.channel_id
                        == derive_space_key_line_id(operation.scope.room_id))
        }
        // Category lifecycle is Space-wide organisation (SPACE_GOVERNANCE);
        // a channel's placement is part of that channel's own authority, so
        // it follows CHANNEL_ACCESS_GRANTED/CHANNEL_KEY_EPOCH's shape
        // (channel-scoped, requiring a channel proof since it is never the
        // channel scope's first operation).
        DecodedRoomScopedControlAction::CategoryCreated(_)
        | DecodedRoomScopedControlAction::CategoryUpdated(_)
        | DecodedRoomScopedControlAction::CategoryArchived(_) => public,
        DecodedRoomScopedControlAction::ChannelPlacementSet(_) => channel,
        // Space-governance only: the Space avatar is members-only, and only
        // parties who see this scope's operations ever see its content key
        // (ADR 0055 plan slice S24a, owner decision 22).
        DecodedRoomScopedControlAction::SpaceAvatarSet(_) => public,
        // Space-governance only (ADR 0055 plan slice S25a, owner decision
        // 23): the join policy is Space-wide governance, like the category
        // and avatar actions above, not a channel-scoped concern.
        DecodedRoomScopedControlAction::SpaceJoinPolicySet(_)
        | DecodedRoomScopedControlAction::SpaceInfrastructureSet(_) => public,
        // ADR 0055 plan slice S33a, owner decision 30: roles and the Admin
        // class are Space-wide governance and name no channel.
        DecodedRoomScopedControlAction::RoleDefined(_)
        | DecodedRoomScopedControlAction::RoleUpdated(_)
        | DecodedRoomScopedControlAction::RoleDeleted(_)
        | DecodedRoomScopedControlAction::RoleAssigned(_)
        | DecodedRoomScopedControlAction::RoleUnassigned(_)
        | DecodedRoomScopedControlAction::AdminAppointed(_)
        | DecodedRoomScopedControlAction::AdminRemoved(_) => public,
        // Soundboard (2026-11-18 design 2.1): a Space's sound pack is
        // Space-wide governance, one record per sound like a role, and so is
        // whether its members may play their own sounds.
        DecodedRoomScopedControlAction::SpaceSoundAdded(_)
        | DecodedRoomScopedControlAction::SpaceSoundUpdated(_)
        | DecodedRoomScopedControlAction::SpaceSoundRemoved(_)
        | DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_) => public,
        // ADR 0055 plan slice S35: Space-wide governance, like the join
        // policy it sits beside.
        DecodedRoomScopedControlAction::SpaceHistoryPolicySet(_)
        | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_) => public,
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_) => channel,
        // ADR 0061: a category is Space-wide organisation, so its overrides
        // are too; a channel's sync is part of that channel's own authority,
        // beside its placement.
        DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_) => public,
        DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_) => channel,
        // ADR 0055 plan slice S41a: a channel's name, topic, deletion and
        // pins reach only its readers, and the Space scope never names a
        // channel; the Space's own name and deletion are Space-wide
        // governance.
        DecodedRoomScopedControlAction::ChannelUpdated(_)
        | DecodedRoomScopedControlAction::ChannelArchived(_)
        | DecodedRoomScopedControlAction::MessagePinned(_)
        | DecodedRoomScopedControlAction::MessageUnpinned(_) => channel,
        // Threads: a thread's title and a forum's tags reach only the
        // channel's readers, as its name does.
        DecodedRoomScopedControlAction::ThreadCreated(_)
        | DecodedRoomScopedControlAction::ThreadUpdated(_)
        | DecodedRoomScopedControlAction::ForumTagsSet(_) => channel,
        DecodedRoomScopedControlAction::SpaceUpdated(_)
        | DecodedRoomScopedControlAction::SpaceArchived(_) => public,
        // ADR 0066 section 7, hostile audit GV-1: a void lives in the scope of the record it
        // voids -- a channel's prune, access revocation or override in that channel's scope --
        // so the Space scope never names a channel record.
        DecodedRoomScopedControlAction::LossVoided(_) => public || channel,
        // ADR 0063: ownership is Space-wide, like the Admin class only the
        // owner appoints.
        DecodedRoomScopedControlAction::OwnershipOffered(_)
        | DecodedRoomScopedControlAction::OwnershipAccepted(_)
        | DecodedRoomScopedControlAction::OwnershipOfferClosed(_) => public,
        // Test round 1, T34: every member enforces the word filter, so it is
        // Space-wide governance; an approval names a message of one channel
        // and reaches only its readers, as a pin does.
        DecodedRoomScopedControlAction::WordFilterSet(_)
        | DecodedRoomScopedControlAction::WordFilterEntriesSet(_) => public,
        // AutoMod (2026-11-27): every member enforces it, so it is Space-wide
        // governance beside the word filter.
        DecodedRoomScopedControlAction::AutoModSet(_)
        | DecodedRoomScopedControlAction::AutoModLinkDomainsSet(_) => public,
        DecodedRoomScopedControlAction::MessageApproved(_) => channel,
        // P-MODERATION-SCALE: a purge names an account, never a channel, and
        // the new-member wait is Space-wide; a prune and slow mode reach only
        // the channel's readers, as its name does.
        DecodedRoomScopedControlAction::MemberPurged(_)
        | DecodedRoomScopedControlAction::NewMemberWaitSet(_) => public,
        // Moderation pack: a timeout names an account, never a channel, and
        // the join guard is Space-wide, like the join policy.
        DecodedRoomScopedControlAction::MemberTimedOut(_)
        | DecodedRoomScopedControlAction::SpaceJoinGuardSet(_) => public,
        // Space onboarding: Space-wide, like the new-member wait; an
        // acceptance names a membership, never a channel.
        DecodedRoomScopedControlAction::OnboardingSet(_)
        | DecodedRoomScopedControlAction::OnboardingAccepted(_) => public,
        // B1.3: a step of its author's own Space chain.
        DecodedRoomScopedControlAction::CreationBucketOpened(_) => public,
        // ADR 0062 R3: a device's past fix is Space-wide; it names chains by scope id only.
        DecodedRoomScopedControlAction::DevicePastFixed(_) => public,
        DecodedRoomScopedControlAction::ContentPruned(_)
        | DecodedRoomScopedControlAction::ChannelSlowModeSet(_) => channel,
        // 6e E1: a join link admits to the whole Space, so its records are
        // Space-wide governance, as invites are.
        DecodedRoomScopedControlAction::JoinLinkCreated(_)
        | DecodedRoomScopedControlAction::JoinLinkRevoked(_) => public,
        // P-SPACE-CHECKPOINTS: a checkpoint covers the scope it is written
        // in, the Space's or, since slice SC5, after its genesis a channel's
        // own, which only its readers receive.
        DecodedRoomScopedControlAction::GovernanceCheckpoint(_) => public || channel,
        // P-FORWARD-COMPAT slice 4: which scope an unknown kind belongs in is
        // the newer build's to say; any governance scope stores it.
        DecodedRoomScopedControlAction::Unknown(_) => public || channel_scope,
    };
    if !allowed {
        return Err(RoomScopedControlDecodeError::WrongScope);
    }
    if let DecodedRoomScopedControlAction::TargetInviteCreated(invite) = &decoded
        && operation.created_at_ms >= invite.expires_at_ms
    {
        return Err(RoomScopedControlDecodeError::InvalidInviteWindow);
    }
    // 6e E1: a link that expires as it is created admits nobody.
    if let DecodedRoomScopedControlAction::JoinLinkCreated(link) = &decoded
        && link
            .expires_at_ms
            .is_some_and(|expires_at_ms| operation.created_at_ms >= expires_at_ms)
    {
        return Err(RoomScopedControlDecodeError::InvalidInviteWindow);
    }
    Ok(decoded)
}
